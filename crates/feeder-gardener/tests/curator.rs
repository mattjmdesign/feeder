use std::path::PathBuf;

use feeder_core::gardener::{MAX_EDITS_PER_RUN, Scope};
use feeder_core::{
    ChangeAction, Curation, FlagKind, FlagStatus, Kind, NewFlag, NewUpdate, OnSimilar, PageDraft, PageFilter, ProposalStatus, Provenance,
    Standing, Store,
};
use feeder_gardener::{GardenerStore, GardenerStoreExt, migrate};

struct TempStore {
    store: Store,
    dir: PathBuf,
}

impl Drop for TempStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_store(tag: &str) -> TempStore {
    let dir = std::env::temp_dir().join(format!("feeder-gardener-{tag}-{}-{}", std::process::id(), fastrand::u32(..)));
    let store = Store::open(&dir).expect("store opens");
    migrate(&store).expect("Curator tables");
    TempStore { store, dir }
}

fn draft(title: &str, body: &str) -> PageDraft {
    PageDraft { kind: Kind::Note, topic: Some("tooling".into()), title: title.into(), tags: vec![], body: body.into() }
}

fn cites(reason: &str, flags: &[i64]) -> Provenance {
    Provenance { reason: reason.into(), flags: flags.to_vec(), updates: vec![] }
}

fn missing(note: &str) -> NewFlag {
    NewFlag { kind: FlagKind::Missing, page_id: None, project_id: None, note: note.into(), suggestion: None }
}

#[test]
fn curator_dismissals_are_logged_and_share_the_page_edit_budget() {
    use feeder_core::gardener::Backend;

    let scratch = temp_store("dismissal-budget");
    let store = &scratch.store;
    let runs = GardenerStore::new(store).unwrap();
    let run = store.start_gardener_run(Backend::Codex).unwrap();
    let mut dismissed = Vec::new();
    for n in 0..MAX_EDITS_PER_RUN - 1 {
        let flag = store.flag_knowledge(missing(&format!("Potential evidence gap {n}")), "Codex").unwrap();
        assert!(store.dismiss_gardener_flag(run, flag.id, " ").is_err());
        store.dismiss_gardener_flag(run, flag.id, "The current internal guide already answers it.").unwrap();
        dismissed.push(flag.id);
    }
    let gap = store.flag_knowledge(missing("A new release step"), "Codex").unwrap();
    store
        .curate_gardener_run(
            &runs,
            run,
            Curation::Create { draft: draft("Release smoke test", "Run the smoke test before signing."), project_id: None },
            &cites("Record the new step", &[gap.id]),
        )
        .unwrap();
    let extra = store.flag_knowledge(missing("Something else to check"), "Codex").unwrap();
    assert!(store.dismiss_gardener_flag(run, extra.id, "The release guide covers it.").is_err());
    assert_eq!(store.flag(extra.id).unwrap().unwrap().status, FlagStatus::Open);
    assert_eq!(store.curator_dismissed_flag_ids(run).unwrap(), dismissed);
    assert_eq!(store.gardener_run(run).unwrap().unwrap().edits, 5);
}

#[test]
fn curator_links_current_local_and_shared_notes_with_provenance() {
    use feeder_core::gardener::Backend;
    use feeder_core::{HUMAN_AUTHOR, OnSimilar};

    let scratch = temp_store("links");
    let store = &scratch.store;
    let runs = GardenerStore::new(store).unwrap();
    let alpha = store.project_named("Alpha", None).unwrap();
    let beta = store.project_named("Beta", None).unwrap();
    let page = |title, project_id| {
        store.create_page(draft(title, "Use the signing checklist."), HUMAN_AUTHOR, project_id, OnSimilar::Allow).unwrap()
    };
    let local = page("Signing Alpha", Some(alpha.id));
    let shared = page("Signing checklist", None);
    let other = page("Signing Beta", Some(beta.id));
    let archived = page("Signing old builds", Some(alpha.id));
    store.set_page_standing(archived.id, Standing::Archived).unwrap();
    let flag = store.flag_knowledge(NewFlag { project_id: Some(alpha.id), ..missing("Missing the signing workflow") }, "Codex").unwrap();
    let run = store.start_scoped_gardener_run(Backend::Codex, Scope::Project(alpha.id)).unwrap();
    let provenance = cites("The flag shows a missing workflow.", &[flag.id]);
    let link = |id| format!("[Signing checklist](feeder://notebook/{id})");
    let write = |body: &str| {
        store.curate_gardener_run(
            &runs,
            run,
            Curation::Create { draft: draft("Release signing workflow", body), project_id: None },
            &provenance,
        )
    };
    for id in [other.id, archived.id, i64::MAX] {
        assert!(write(&link(id)).is_err());
    }
    assert_eq!(store.flag(flag.id).unwrap().unwrap().status, FlagStatus::Open);
    let result = write(&format!("Read {} and {} before you sign.", link(local.id), link(shared.id))).unwrap();
    assert_eq!(result.change.source_flags, [flag.id]);
    assert!(result.page.body.contains(&link(shared.id)));
    store.revert_change(result.change.id, HUMAN_AUTHOR).unwrap();
    assert_eq!(store.flag(flag.id).unwrap().unwrap().status, FlagStatus::Open);
}

#[test]
fn stale_proposals_preserve_the_note_and_leave_flags_open() {
    use feeder_core::gardener::Backend;

    let t = temp_store("stale-proposals");
    let s = &t.store;
    let runs = GardenerStore::new(s).unwrap();
    let title = "Review the release checklist";
    let original = "Original checklist for a small release.";
    let page = s.create_page(draft(title, original), "Codex", None, OnSimilar::Refuse).unwrap();
    let flag = s.flag_knowledge(missing("Missing signing verification"), "Codex").unwrap();
    let run = s.start_gardener_run(Backend::OpenCode).unwrap();
    let provenance = cites("Flag names a missing check", &[flag.id]);
    let proposal = s
        .propose_gardener_run(
            &runs,
            run,
            Curation::Revise { page_id: page.id, draft: draft(title, "Original checklist. Verify signing before publishing.") },
            &provenance,
        )
        .unwrap();
    let intervening = s.revise_page(page.id, draft("Updated release checklist", original), "Claude Code").unwrap();
    assert!(s.apply_curator_proposal(proposal.id).is_err());
    assert_eq!(s.page(page.id).unwrap(), Some(intervening));
    assert_eq!(s.curator_proposal(proposal.id).unwrap().unwrap().status, ProposalStatus::Pending);
    assert_eq!(s.flag(flag.id).unwrap().unwrap().status, FlagStatus::Open);
}

#[test]
fn upgrading_keeps_existing_revision_proposals_readable_and_requires_a_fresh_proposal_to_apply() {
    use feeder_core::gardener::Backend;

    let t = temp_store("legacy-proposals");
    let s = &t.store;
    let runs = GardenerStore::new(s).unwrap();
    let title = "Review the release checklist";
    let original = "Original checklist for a small release.";
    let page = s.create_page(draft(title, original), "Codex", None, OnSimilar::Refuse).unwrap();
    let flag = s.flag_knowledge(missing("Missing signing verification"), "Codex").unwrap();
    let run = s.start_gardener_run(Backend::OpenCode).unwrap();
    let provenance = cites("Flag names a missing check", &[flag.id]);
    let revised = "Verify signing before publishing.";
    let revision = || Curation::Revise { page_id: page.id, draft: draft(title, revised) };
    let legacy = s.propose_gardener_run(&runs, run, revision(), &provenance).unwrap();
    s.connection().execute("ALTER TABLE curator_proposals DROP COLUMN before_state", []).unwrap();
    s.connection().pragma_update(None, "user_version", 0).unwrap();

    let upgraded = Store::open(&t.dir).unwrap();
    let upgraded_runs = GardenerStore::new(&upgraded).unwrap();
    assert_eq!(upgraded.curator_proposal(legacy.id).unwrap(), Some(legacy.clone()));
    assert!(upgraded.apply_curator_proposal(legacy.id).is_err());
    assert_eq!(upgraded.page(page.id).unwrap().unwrap().body, original);
    assert_eq!(upgraded.dismiss_curator_proposal(legacy.id).unwrap().status, ProposalStatus::Dismissed);

    let fresh = upgraded.propose_gardener_run(&upgraded_runs, run, revision(), &provenance).unwrap();
    assert_eq!(upgraded.apply_curator_proposal(fresh.id).unwrap().page.body, revised);
}

#[test]
fn proposals_wait_for_approval_and_apply_or_dismiss_cleanly() {
    use feeder_core::gardener::Backend;

    let t = temp_store("proposals");
    let s = &t.store;
    let runs = GardenerStore::new(s).unwrap();
    let flag1 = s.flag_knowledge(missing("Missing changelog check"), "Codex").expect("flag 1");
    let flag2 = s.flag_knowledge(missing("Missing Sparkle check"), "Codex").expect("flag 2");
    let run = s.start_gardener_run(Backend::OpenCode).expect("start run");

    let p1 = s
        .propose_gardener_run(
            &runs,
            run,
            Curation::Create { draft: draft("Check the changelog", "Run `scripts/changelog.sh --check`."), project_id: None },
            &cites("Flag 1 reported the missing check", &[flag1.id]),
        )
        .expect("propose create");
    assert_eq!(p1.status, ProposalStatus::Pending);
    assert_eq!(p1.action, ChangeAction::Created);
    assert!(s.pages(&PageFilter::default()).expect("list pages").is_empty(), "not written until applied");
    assert_eq!(s.flag(flag1.id).expect("read flag").expect("exists").status, FlagStatus::Open);

    let dup = s.propose_gardener_run(
        &runs,
        run,
        Curation::Create { draft: draft("Check the changelog", "Duplicate proposal in same run."), project_id: None },
        &cites("Duplicate", &[flag1.id]),
    );
    assert!(dup.is_err(), "duplicate pending proposal in the same session is refused");

    let p2 = s
        .propose_gardener_run(
            &runs,
            run,
            Curation::Create { draft: draft("Fetch Sparkle before clippy", "Use `scripts/fetch-sparkle.sh`."), project_id: None },
            &cites("Flag 2 reported Sparkle clippy command", &[flag2.id]),
        )
        .expect("propose second create");

    let applied = s.apply_curator_proposal(p1.id).expect("apply p1");
    assert_eq!(applied.page.title, "Check the changelog");
    assert_eq!(s.flag(flag1.id).expect("read flag 1").expect("exists").status, FlagStatus::Resolved);
    let p1_after = s.curator_proposal(p1.id).expect("read p1").expect("exists");
    assert_eq!(p1_after.status, ProposalStatus::Applied);
    assert_eq!(p1_after.page_id, Some(applied.page.id));
    assert_eq!(p1_after.change_id, Some(applied.change.id));
    assert!(s.apply_curator_proposal(p1.id).is_err(), "cannot apply twice");

    let dismissed = s.dismiss_curator_proposal(p2.id).expect("dismiss p2");
    assert_eq!(dismissed.status, ProposalStatus::Dismissed);
    assert!(s.dismiss_curator_proposal(p2.id).is_err(), "cannot dismiss twice");
    assert_eq!(s.flag(flag2.id).expect("read flag 2").expect("exists").status, FlagStatus::Open);
}

#[test]
fn global_curator_can_revise_and_create_shared_notes_from_project_evidence() {
    use feeder_core::gardener::Backend;

    let t = temp_store("shared-curation");
    let s = &t.store;
    let runs = GardenerStore::new(s).unwrap();
    let alpha = s.project_named("Alpha", None).unwrap();
    let beta = s.project_named("Beta", None).unwrap();
    let shared = s.create_page(draft("Shared SQLite rule", "Keep write locks brief."), "Codex", None, OnSimilar::Refuse).unwrap();
    let alpha_only = s.create_page(draft("Alpha deploy steps", "Run alpha deploy."), "Codex", Some(alpha.id), OnSimilar::Refuse).unwrap();
    let alpha_flag = s
        .flag_knowledge(NewFlag { project_id: Some(alpha.id), page_id: Some(shared.id), ..missing("Add busy_timeout guidance") }, "Codex")
        .unwrap();
    let beta_update = s
        .post(beta.id, NewUpdate { agent: "Codex".into(), body: "Done: raised busy_timeout to 5s.".into(), ..Default::default() })
        .unwrap();
    let run = s.start_gardener_run(Backend::Codex).unwrap();

    let revised = s
        .propose_gardener_run(
            &runs,
            run,
            Curation::Revise { page_id: shared.id, draft: draft("Shared SQLite rule", "Keep write locks brief and set busy_timeout.") },
            &Provenance { reason: "Observed across Alpha and Beta".into(), flags: vec![alpha_flag.id], updates: vec![beta_update.id] },
        )
        .expect("revise shared note with multi-project evidence");
    assert_eq!(revised.project_id, None);
    assert_eq!(s.apply_curator_proposal(revised.id).unwrap().page.project_id, None);

    let created_shared = s
        .propose_gardener_run(
            &runs,
            run,
            Curation::CreateShared { draft: draft("Cross-project lock rule", "Always copy media before SQLite transactions.") },
            &Provenance { reason: "Applies everywhere".into(), flags: vec![], updates: vec![beta_update.id] },
        )
        .expect("create shared note from single project update");
    assert_eq!(created_shared.project_id, None);

    let cross_project = s.propose_gardener_run(
        &runs,
        run,
        Curation::Revise { page_id: alpha_only.id, draft: draft("Alpha deploy steps", "Wrong project edit.") },
        &Provenance { reason: "Beta update".into(), flags: vec![], updates: vec![beta_update.id] },
    );
    assert!(cross_project.is_err(), "project-specific notes reject foreign project evidence");
}

#[test]
fn curator_schema_upgrades_an_old_database() {
    let t = temp_store("old-database");
    t.store
        .connection()
        .execute_batch(
            "DROP INDEX IF EXISTS notebook_changes_by_run;
             DROP INDEX IF EXISTS knowledge_flags_by_update;
             ALTER TABLE notebook_changes DROP COLUMN gardener_run_id;
             ALTER TABLE notebook_changes DROP COLUMN source_flags;
             ALTER TABLE notebook_changes DROP COLUMN after_state;
             ALTER TABLE knowledge_flags DROP COLUMN source_update_id;
             PRAGMA user_version = 0;",
        )
        .expect("simulate a database from before the Curator columns");

    let reopened = Store::open(&t.dir).expect("old database opens");
    migrate(&reopened).expect("Curator migration upgrades the old database");

    for (table, column) in [
        ("gardener_runs", "owner_pid"),
        ("gardener_runs", "project_id"),
        ("gardener_runs", "read_only"),
        ("notebook_changes", "gardener_run_id"),
        ("notebook_changes", "source_flags"),
        ("notebook_changes", "after_state"),
        ("knowledge_flags", "source_update_id"),
    ] {
        let has_column: bool = reopened
            .connection()
            .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)", [table, column], |r| r.get(0))
            .expect("read table columns");
        assert!(has_column, "{table}.{column} was added");
    }

    for index in ["notebook_changes_by_run", "knowledge_flags_by_update", "curator_proposals_by_status", "gardener_runs_by_status"] {
        let exists: bool = reopened
            .connection()
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)", [index], |r| r.get(0))
            .expect("read indexes");
        assert!(exists, "{index} exists");
    }

    let project = reopened.project_named("Old database", None).expect("create project");
    let update = reopened
        .post(project.id, NewUpdate { agent: "Codex".into(), body: "Done: upgraded the Curator schema.".into(), ..Default::default() })
        .expect("post update");
    let flag = reopened
        .flag_knowledge_with_source(missing("Link the schema upgrade to its update"), "Codex", Some(update.id))
        .expect("flag update");
    assert_eq!(flag.source_update_id, Some(update.id));
    let statuses = reopened.feed_review_statuses(&[update.id]).expect("read review statuses");
    assert!(statuses.contains_key(&update.id));
    assert!(reopened.curator_chats(10).expect("list chats on the upgraded database").is_empty());

    migrate(&reopened).expect("a second migration is a no-op");
}
