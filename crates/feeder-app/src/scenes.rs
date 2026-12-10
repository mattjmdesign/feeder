use rune::TextEdit;

use crate::{OnboardingStep, State, Tab, ToastItem, ToastKind, gardener};

fn settings_tools_demo(s: &mut State, editing: Option<feeder_core::setup::Tool>) {
    s.curator_sign_in.demo();
    s.agents.demo(editing);
    s.nav.settings_page = crate::widgets::SettingsPage::Agents;
    s.nav.settings_open = true;
}

fn curator_demo_state(s: &mut State) {
    let all = feeder_core::gardener::Backend::ALL.to_vec();
    s.notebook.preview_backends = Some(all.clone());
    s.notebook.gardener.backends = all;
    s.curator_sign_in.demo();
    s.curator.demo();
}

fn skills_detail_demo(s: &mut State, file: Option<&str>) {
    s.nav.tab = Tab::Skills;
    s.skills.select_scene_skill(&["emil-design-eng", "rust-best-practices"], file);
}

fn skills_menu_demo(s: &mut State) {
    skills_detail_demo(s, None);
    s.skills.manage_menu = Some(crate::skills::ManageTarget::Skill("emil-design-eng".into()));
}

fn skills_review_demo(s: &mut State) {
    s.skills.set_scene_review(crate::skills::SceneReview::Skill(crate::skills::ReviewAction::Delete));
    skills_detail_demo(s, None);
}

fn skills_package_review_demo(s: &mut State) {
    s.nav.tab = Tab::Skills;
    s.skills.set_scene_review(crate::skills::SceneReview::Package("repo:example/coss-ui".into(), crate::skills::ReviewAction::Delete));
}

fn skills_disabled_demo(s: &mut State) {
    s.nav.tab = Tab::Skills;
    s.skills.set_shelf(crate::skills::SkillShelf::Disabled);
}

fn skills_sync_check_demo(s: &mut State) {
    s.nav.tab = Tab::Skills;
    s.skills.set_shelf(crate::skills::SkillShelf::Installed);
    let own = |names: &[&str]| names.iter().map(ToString::to_string).collect();
    s.skills.sync_check = Some(crate::skills::model::SyncCheck::Ready(feeder_core::skills::SyncPreview {
        new: own(&["release-notes", "sql-review", "pdf-forms"]),
        updates: own(&["emil-design-eng"]),
        edited: own(&["brand-voice"]),
    }));
}

fn skills_design_demo(s: &mut State) {
    s.nav.tab = Tab::Skills;
    s.skills.set_shelf(crate::skills::SkillShelf::Collection("domain:design-motion".into()));
}

fn skills_activity_demo(s: &mut State) {
    use feeder_core::skills::{SkillEvent, SkillEventKind};
    let now = s.now;
    let event = |id: i64, minutes: i64, client: &str, kind: SkillEventKind, skill: Option<&str>, query: Option<&str>, results: &[&str]| {
        SkillEvent {
            id,
            at: now - minutes * 60_000,
            client: Some(client.to_string()),
            kind,
            query: query.map(str::to_string),
            skill: skill.map(str::to_string),
            detail: None,
            results: results.iter().map(|name| (*name).to_string()).collect(),
            left_out: 0,
            micros: 40_000,
        }
    };
    s.nav.tab = Tab::Skills;
    s.skills.scene_activity = true;
    s.skills.set_activity(vec![
        event(1, 240, "claude-code", SkillEventKind::Connect, None, None, &[]),
        event(
            2,
            180,
            "claude-code",
            SkillEventKind::Search,
            None,
            Some("improve a complex interaction"),
            &["emil-design-eng", "interface-details"],
        ),
        event(3, 179, "claude-code", SkillEventKind::Read, Some("emil-design-eng"), None, &[]),
        event(4, 120, "codex", SkillEventKind::Search, None, Some("review rust before release"), &["rust-review", "rust-best-practices"]),
        event(5, 119, "codex", SkillEventKind::Read, Some("rust-review"), None, &[]),
        event(6, 60, "opencode", SkillEventKind::Search, None, Some("experience first tradeoffs"), &["principle-experience-first"]),
        event(7, 59, "opencode", SkillEventKind::Read, Some("principle-experience-first"), None, &[]),
        event(8, 12, "probe", SkillEventKind::Read, Some("probe-skill"), None, &[]),
    ]);
    s.skills.set_shelf(crate::skills::SkillShelf::Activity);
}

fn curator_background_demo(s: &mut State) {
    use crate::curator_chat::{Chat, Item, Phase};
    s.nav.tab = Tab::Curator;
    let mut running = Chat { phase: Phase::Working, backend: Some(feeder_core::gardener::Backend::ClaudeCode), ..Chat::default() };
    running.items.push(Item::You("Review the last three updates and flag anything stale.".into()));
    running.items.push(Item::Reply("Checking the project brief against the latest evidence.".into()));
    *running.last_run.lock().unwrap() = Some(41);
    s.notebook.chat.background = Some(Box::new(running));
    s.notebook.preview_chats = Some(vec![feeder_core::gardener::ChatSummary {
        run_id: 41,
        started_at: s.now - 4 * 60_000,
        mode: feeder_core::gardener::SessionMode::Review,
        scope: feeder_core::gardener::Scope::Notebook,
        title: "Review the last three updates".into(),
        edits: 0,
        truncated: false,
    }]);
}

fn feed_project_demo(s: &mut State) {
    s.nav.tab = Tab::Feed;
    s.nav.auto_open_first_project = true;
}

fn notebook_capture_demo(s: &mut State) {
    s.nav.tab = Tab::Notebook;
    s.notebook.capture = Some(crate::notebook::CaptureEditor::default());
}

fn tasks_done_demo(s: &mut State) {
    s.nav.tab = Tab::Tasks;
    s.planner.show_done = true;
}

pub type Scene = (&'static str, fn(&mut State));

pub fn scenes() -> &'static [Scene] {
    &[
        ("app-icon", |s| s.icon = true),
        ("onboarding-connect", |s| {
            s.settings.onboarding_skipped = false;
            s.nav.onboarding_step = Some(OnboardingStep::Connect);
        }),
        ("onboarding-first-update", |s| {
            s.settings.onboarding_skipped = false;
            s.nav.onboarding_step = Some(OnboardingStep::FirstUpdate);
        }),
        ("onboarding-curator", |s| {
            s.settings.onboarding_skipped = false;
            s.nav.onboarding_step = Some(OnboardingStep::Curator);
        }),
        ("onboarding-skipped", |s| s.settings.onboarding_skipped = true),
        ("toast-update", |s| {
            s.settings.onboarding_skipped = true;
            s.push_toast(
                "app-update",
                ToastItem {
                    title: "Feeder is up to date".into(),
                    description: Some("Feeder 0.5.12 is the newest version available.".into()),
                    kind: ToastKind::Info,
                },
                None,
            );
        }),
        #[cfg(feeder_sparkle)]
        ("update-popover", |s| {
            s.settings.onboarding_skipped = true;
            s.updates.demo_available();
        }),
        ("feed", |s| s.nav.tab = Tab::Feed),
        ("feed-project", feed_project_demo),
        ("notebook", |s| s.nav.tab = Tab::Notebook),
        ("notebook-capture", notebook_capture_demo),
        ("notebook-page", |s| {
            s.nav.tab = Tab::Notebook;
            s.notebook.auto_open_first = true;
        }),
        ("curator", |s| s.nav.tab = Tab::Curator),
        ("skills", |s| s.nav.tab = Tab::Skills),
        ("tasks", |s| s.nav.tab = Tab::Tasks),
        ("tasks-done", tasks_done_demo),
        ("calendar", |s| s.nav.tab = Tab::Calendar),
        ("progress", |s| s.nav.tab = Tab::Progress),
        ("skills-design", skills_design_demo),
        ("skills-activity", skills_activity_demo),
        ("skills-detail", |s| skills_detail_demo(s, None)),
        ("skills-menu", skills_menu_demo),
        ("skills-review", skills_review_demo),
        ("skills-package-review", skills_package_review_demo),
        ("skills-disabled", skills_disabled_demo),
        ("skills-sync-check", skills_sync_check_demo),
        ("notebook-gardener", |s| s.nav.tab = Tab::Curator),
        ("notebook-gardener-session", |s| {
            s.nav.tab = Tab::Curator;
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, feeder_gardener::demo_events());
        }),
        ("notebook-gardener-notice", |s| {
            s.nav.tab = Tab::Curator;
            let mut events = feeder_gardener::demo_events();
            events
                .insert(1, feeder_core::gardener::Event::Notice("This provider doesn't support a custom model; using its default.".into()));
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, events);
        }),
        ("notebook-gardener-working", |s| {
            s.nav.tab = Tab::Curator;
            let mut events = feeder_gardener::demo_events();
            events.truncate(11);
            events.push(feeder_core::gardener::Event::ToolStarted(feeder_core::gardener::ToolCall {
                id: "t5".into(),
                name: "search_notebook".into(),
                input: Default::default(),
            }));
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, events);
        }),
        ("notebook-curator-background", curator_background_demo),
        ("notebook-curator-history", |s| {
            use feeder_core::gardener::{ChatSummary, Scope, SessionMode};
            s.nav.tab = Tab::Curator;
            s.notebook.preview_chats = Some(vec![
                ChatSummary {
                    run_id: 2,
                    started_at: s.now - 40 * 60_000,
                    mode: SessionMode::Ask,
                    scope: Scope::Notebook,
                    title: "How do we ship the Mac app?".into(),
                    edits: 0,
                    truncated: false,
                },
                ChatSummary {
                    run_id: 1,
                    started_at: s.now - 26 * 3_600_000,
                    mode: SessionMode::Review,
                    scope: Scope::Notebook,
                    title: "Review Open Flags".into(),
                    edits: 2,
                    truncated: false,
                },
            ]);
        }),
        ("notebook-curator-revision", |s| {
            use feeder_core::gardener::{Event, ToolCall};
            s.nav.tab = Tab::Curator;
            let events = vec![
                Event::Started,
                Event::Text("Flag 2 says the busy timeout and writer rule are missing, so I'm adding them to the SQLite page.".into()),
                Event::ToolStarted(ToolCall {
                    id: "w".into(),
                    name: "write_page".into(),
                    input: r#"{"id":1,"title":"SQLite returns SQLITE_BUSY under parallel writes"}"#.parse().unwrap_or_default(),
                }),
                Event::ToolFinished { id: "w".into(), output: "Revised page #1".into(), failed: false },
                Event::Text("Updated the SQLite page with the timeout value and the one-writer rule from flag 2.".into()),
                Event::TurnFinished,
            ];
            s.notebook.preview_changes = Some(vec![feeder_core::Change {
                id: 1,
                page_id: 1,
                page_title: "SQLite returns SQLITE_BUSY under parallel writes".into(),
                action: feeder_core::ChangeAction::Revised,
                agent: feeder_core::GARDENER.into(),
                reason: Some("Flag 2: timeout value and writer rule missing".into()),
                before: Some(feeder_core::PageSnapshot {
                    kind: "pitfall".into(),
                    topic: "rust".into(),
                    title: "SQLite returns SQLITE_BUSY under parallel writes".into(),
                    tags: vec!["rust".into(), "sqlite".into()],
                    body: "## What happened\n\nTwo worker threads writing the same database failed with 'database is locked' under load.\n\n## Why\n\nEach connection opened in the default rollback journal mode, which locks the whole file for every write.\n\n## Takeaway\n\nOpen every connection in WAL mode and set a busy timeout before the first write.".into(),
                }),
                created_at: s.now,
                reverted_at: None,
                undoes: None,
                source_updates: vec![],
                gardener_run_id: None,
                source_flags: vec![2],
            }]);
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, events);
        }),
        ("curator-proposal", |s| {
            use feeder_core::gardener::{Event, ToolCall};
            s.nav.tab = Tab::Curator;
            let events = vec![
                Event::Started,
                Event::ToolStarted(ToolCall {
                    id: "w".into(),
                    name: "write_page".into(),
                    input: r###"{"id":1,"title":"SQLite returns SQLITE_BUSY under parallel writes","reason":"Add the 5,000 ms busy_timeout and single-writer channel rule from flag #2.","body":"## What happened\n\nTwo worker threads writing the same database failed with 'database is locked' under load.\n\n## Why\n\nEach connection opened in the default rollback journal mode, which locks the whole file for every write.\n\n## Takeaway\n\nOpen every connection in WAL mode, set `PRAGMA busy_timeout = 5000`, and route writes through a single background worker channel."}"###.parse().unwrap_or_default(),
                }),
                Event::ToolFinished {
                    id: "w".into(),
                    output: r#"{"proposal_id":1,"status":"pending","action":"revised","page_id":1}"#.into(),
                    failed: false,
                },
                Event::TurnFinished,
            ];
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::OpenCode, events);
        }),
        ("notebook-curator-diagram", |s| {
            use feeder_core::gardener::Event;
            s.nav.tab = Tab::Curator;
            let answer = "Releases go through one script:\n\n```mermaid\nflowchart LR\n  A[Bump version] --> B[Write release notes]\n  B --> C[scripts/changelog.sh]\n  C --> D[scripts/release.sh]\n  D --> E[Sign + notarize]\n  E --> F[Publish appcast]\n```\n\nThe signing key for the appcast isn't in the Library yet.";
            let events = vec![Event::Started, Event::Text(answer.into()), Event::TurnFinished];
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, events);
            s.notebook.chat.items.insert(0, crate::curator_chat::Item::You("How do we ship the Mac app?".into()));
        }),
        ("notebook-curator-streaming", |s| {
            use feeder_core::gardener::Event;
            s.nav.tab = Tab::Curator;
            let partial = "Open every connection in **WAL mode** and set a busy timeout. See [SQLite returns SQLITE_BUSY](feeder://noteb";
            let events = vec![Event::Started, Event::Text(partial.into())];
            gardener::replay(&mut s.notebook.chat, feeder_core::gardener::Backend::ClaudeCode, events);
            s.notebook.chat.items.insert(0, crate::curator_chat::Item::You("Why do our parallel writes fail?".into()));
        }),
        ("notebook-curator-signin", |s| {
            use feeder_core::gardener::{Backend, Event};
            s.nav.tab = Tab::Curator;
            gardener::replay(&mut s.notebook.chat, Backend::Codex, vec![Event::Started, Event::NeedsSignIn, Event::Ended]);
            s.notebook.chat.items.insert(0, crate::curator_chat::Item::You("How do we sign releases?".into()));
        }),
        ("notebook-curator-saved", |s| {
            s.nav.tab = Tab::Curator;
            let mut events = feeder_gardener::demo_events();
            events.retain(|e| !matches!(e, feeder_core::gardener::Event::Ended));
            {
                use feeder_core::gardener::{ChatSummary, Scope, SessionMode};
                s.notebook.preview_chats = Some(vec![
                    ChatSummary {
                        run_id: 2,
                        started_at: s.now - 40 * 60_000,
                        mode: SessionMode::Ask,
                        scope: Scope::Notebook,
                        title: "How do we ship the Mac app?".into(),
                        edits: 0,
                        truncated: false,
                    },
                    ChatSummary {
                        run_id: 1,
                        started_at: s.now - 26 * 3_600_000,
                        mode: SessionMode::Review,
                        scope: Scope::Notebook,
                        title: "What changed in the release notes?".into(),
                        edits: 1,
                        truncated: false,
                    },
                    ChatSummary {
                        run_id: 3,
                        started_at: s.now - 4 * 86_400_000,
                        mode: SessionMode::Ask,
                        scope: Scope::Notebook,
                        title: "Why does SQLite return BUSY under load?".into(),
                        edits: 0,
                        truncated: false,
                    },
                ]);
            }
            gardener::preview_saved(
                &mut s.notebook.chat,
                feeder_core::gardener::Backend::ClaudeCode,
                1,
                "What changed in the release notes?",
                events,
            );
        }),
        ("notebook-no-match", |s| {
            s.nav.tab = Tab::Notebook;
            s.notebook.query = TextEdit::new("appcast signing key");
        }),
        ("notebook-page-linked", |s| {
            s.nav.tab = Tab::Notebook;
            s.notebook.open = Some(1);
        }),
        ("notebook-new", |s| {
            s.nav.tab = Tab::Notebook;
            s.notebook_new_page();
        }),
        ("settings", |s| s.nav.settings_open = true),
        ("settings-tools", |s| {
            s.nav.settings_page = crate::widgets::SettingsPage::Agents;
            s.nav.settings_open = true;
        }),
        ("settings-tools-demo", |s| settings_tools_demo(s, None)),
        ("settings-tools-rename", |s| settings_tools_demo(s, Some(feeder_core::setup::Tool::ClaudeCode))),
        ("settings-curator", |s| {
            curator_demo_state(s);
            s.nav.settings_page = crate::widgets::SettingsPage::Curator;
            s.nav.settings_open = true;
        }),
        ("settings-curator-models", |s| {
            curator_demo_state(s);
            s.curator.open_select = Some("curator-model-claude".into());
            s.nav.settings_page = crate::widgets::SettingsPage::Curator;
            s.nav.settings_open = true;
        }),
        ("settings-curator-partial", |s| {
            use feeder_core::gardener::Backend;
            let partial = vec![Backend::Codex, Backend::Antigravity];
            s.notebook.preview_backends = Some(partial.clone());
            s.notebook.gardener.backends = partial;
            s.curator_sign_in.demo();
            s.curator.prefs = feeder_gardener::CuratorPrefs::default();
            s.nav.settings_page = crate::widgets::SettingsPage::Curator;
            s.nav.settings_open = true;
        }),
        ("curator-none", |s| {
            s.notebook.preview_backends = Some(vec![]);
            s.notebook.gardener.backends = vec![];
            s.curator.prefs = feeder_gardener::CuratorPrefs::default();
            s.nav.tab = Tab::Curator;
        }),
        ("curator-off", |s| {
            let all = feeder_core::gardener::Backend::ALL.to_vec();
            s.notebook.preview_backends = Some(all.clone());
            s.notebook.gardener.backends = all;
            s.curator.prefs = feeder_gardener::CuratorPrefs::default();
            s.nav.tab = Tab::Curator;
        }),
        ("curator-picker", |s| {
            let all = feeder_core::gardener::Backend::ALL.to_vec();
            s.notebook.preview_backends = Some(all.clone());
            s.notebook.gardener.backends = all;
            s.curator_sign_in.demo();
            s.curator.demo();
            s.nav.tab = Tab::Curator;
            s.curator.picker_open = true;
        }),
        ("curator-picker-opencode", |s| {
            use feeder_core::gardener::Backend;
            let all = Backend::ALL.to_vec();
            s.notebook.preview_backends = Some(all.clone());
            s.notebook.gardener.backends = all;
            s.curator_sign_in.demo();
            s.curator.demo_opencode();
            s.notebook.curator_backend = Some(Backend::OpenCode);
            s.nav.tab = Tab::Curator;
            s.curator.picker_open = true;
        }),
    ]
}
