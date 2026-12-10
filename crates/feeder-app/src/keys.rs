use rune::{Key, KeyEvent, Tx};

use crate::{State, Tab, chrome, feed};

pub fn step_selection(ids: &[i64], current: Option<i64>, delta: isize) -> Option<i64> {
    if ids.is_empty() {
        return None;
    }
    let idx = current.and_then(|c| ids.iter().position(|&id| id == c));
    let next = match idx {
        Some(i) => (i as isize + delta).rem_euclid(ids.len() as isize) as usize,
        None if delta >= 0 => 0,
        None => ids.len() - 1,
    };
    Some(ids[next])
}

fn early_shortcuts(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> Option<bool> {
    let nb_editing = s.nav.tab == Tab::Notebook && s.nav.open.is_none() && s.notebook.editor.is_some();
    if nb_editing && !s.search.palette_open && !s.nav.settings_open {
        if e.is_command('s') {
            s.notebook_save();
            return Some(true);
        }
        if e.mods.cmd && e.mods.shift && matches!(&e.key, Key::Text(t) if t.eq_ignore_ascii_case("p")) {
            if let Some(ed) = s.notebook.editor.as_mut() {
                ed.preview = !ed.preview;
            }
            return Some(true);
        }
        if e.is_command('k') && s.notebook.editor.as_ref().is_some_and(|ed| ed.body.focused) {
            return Some(false);
        }
    }
    if e.mods.cmd && e.mods.shift && matches!(&e.key, Key::Text(t) if t.eq_ignore_ascii_case("v")) && !s.is_typing() && !s.nav.settings_open
    {
        s.notebook_start_capture(tx);
        return Some(true);
    }
    if e.is_command('k') {
        if s.search.palette_open {
            s.close_palette();
        } else {
            s.open_palette(tx);
        }
        return Some(true);
    }
    if e.is_command('f') && s.nav.open.is_none() {
        if s.nav.tab == Tab::Notebook {
            s.search.palette_open = false;
            s.dismiss_menus();
            s.close_settings();
            s.feed_pane.set_open(true);
            s.notebook.query.focused = true;
            tx.focus_when_shown("nb-search", false);
            return Some(true);
        }
        if s.nav.tab == Tab::Curator {
            s.search.palette_open = false;
            s.dismiss_menus();
            s.close_settings();
            s.feed_pane.set_open(true);
            s.search.curator.focused = true;
            tx.focus_when_shown("curator-search", false);
            return Some(true);
        }
        if s.nav.tab == Tab::Skills {
            s.search.palette_open = false;
            s.dismiss_menus();
            s.close_settings();
            s.feed_pane.set_open(true);
            s.skills.query.focused = true;
            tx.focus_when_shown("skills-search", false);
            return Some(true);
        }
    }
    if !s.search.palette_open && !s.nav.settings_open && rune_kit::shell::is_sidebar_toggle(e) {
        s.feed_pane.toggle();
        return Some(true);
    }
    if e.is_command('f') {
        s.search.palette_open = false;
        s.dismiss_menus();
        s.close_lightbox();
        s.close_settings();
        if s.nav.open.is_some() {
            s.search.project_open = true;
            s.search.project.focused = true;
            tx.focus_when_shown("project-search", false);
            return Some(true);
        }
        s.select_tab(Tab::Feed, tx);
        s.feed_pane.set_open(true);
        s.search.feed.focused = true;
        tx.focus_when_shown("feed-search", false);
        return Some(true);
    }
    if s.editors.editing.is_none()
        && !nb_editing
        && !s.search.palette_open
        && !s.nav.settings_open
        && s.lightbox.open.is_none()
        && s.nav.delete_confirm.is_none()
        && let Some(tab) = Tab::ALL.iter().copied().find(|tab| tab.shortcut_digit().is_some_and(|digit| e.is_command(digit)))
    {
        if tab == Tab::Curator {
            if s.nav.open.is_some() {
                s.close_project();
            }
            s.open_curator(tx);
        } else {
            s.select_tab(tab, tx);
        }
        return Some(true);
    }
    None
}

fn handle_settings_escape(s: &mut State) {
    if s.curator.open_select.is_some() {
        s.curator.close_select();
    } else if s.agents.is_editing_nickname() {
        s.agents.cancel_nickname_edit();
    } else {
        s.close_settings();
    }
}

fn escape(s: &mut State, tx: &mut Tx) -> bool {
    if s.nav.delete_confirm.is_some() {
        s.nav.delete_confirm = None;
        return true;
    }
    if s.nav.menu_open {
        s.nav.menu_open = false;
        return true;
    }
    if s.nav.post_menu.is_some() {
        s.nav.post_menu = None;
        return true;
    }
    if s.nav.orb_menu.is_some() {
        s.nav.orb_menu = None;
        return true;
    }
    if s.nav.settings_open {
        handle_settings_escape(s);
        return true;
    }
    if s.curator.picker_open {
        if s.curator.open_select.is_some() {
            s.curator.close_select();
        } else {
            s.curator.close_picker();
            tx.focus_when_shown("curator-picker-chip", false);
        }
        return true;
    }
    #[cfg(feeder_sparkle)]
    if s.updates.open {
        s.updates.open = false;
        tx.focus_when_shown("feeder-update-button", false);
        return true;
    }
    if s.nav.tab == Tab::Curator && s.nav.open.is_none() {
        if s.notebook.chat.phase == crate::curator_chat::Phase::Working {
            s.gardener_stop();
            return true;
        }
        if !s.search.curator.text.is_empty() {
            s.search.curator = rune::TextEdit::new("");
            return true;
        }
    }
    if s.nav.tab == Tab::Notebook && s.nav.open.is_none() && s.notebook_escape() {
        return true;
    }
    if s.nav.tab == Tab::Skills && s.nav.open.is_none() && s.skills_escape() {
        return true;
    }
    if crate::planner::is_planner(s.nav.tab) && s.nav.open.is_none() && s.planner_escape() {
        return true;
    }
    if s.editors.editing_update.is_some() {
        s.editors.editing_update = None;
        return true;
    }
    if s.editors.replying_to.is_some() {
        s.editors.replying_to = None;
        return true;
    }
    if s.editors.brief_editing.is_some() {
        s.editors.brief_editing = None;
        return true;
    }
    if s.editors.editing.is_some() {
        s.cancel_rename();
        return true;
    }
    if s.nav.open.is_none()
        && s.nav.tab == Tab::Feed
        && (!s.search.feed.text.is_empty()
            || s.search.feed.focused
            || s.nav.branch_filter.is_some()
            || s.nav.home_filter != crate::HomeFilter::All)
    {
        if !s.search.feed.text.is_empty() {
            s.search.feed.text.clear();
            s.sync_search();
        } else if s.search.feed.focused {
            s.search.feed.focused = false;
        } else if s.nav.branch_filter.take().is_none() {
            s.nav.home_filter = crate::HomeFilter::All;
        }
        return true;
    }
    if s.nav.open.is_some() && (s.search.project_open || !s.search.project.text.is_empty()) {
        if !s.search.project.text.is_empty() {
            s.search.project.text.clear();
        } else {
            s.search.project_open = false;
            s.search.project.focused = false;
        }
        return true;
    }
    if s.nav.open.is_some() {
        s.close_project();
        return true;
    }
    false
}

pub fn on_key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(handled) = early_shortcuts(s, e, tx) {
        return handled;
    }
    if e.is_command(',') {
        s.dismiss_menus();
        s.close_lightbox();
        s.search.palette_open = false;
        s.nav.delete_confirm = None;
        if s.nav.settings_open {
            s.close_settings();
        } else {
            s.nav.settings_open = true;
        }
        s.sync_search();
        return true;
    }
    if let Some(id) = s.lightbox.open {
        match &e.key {
            Key::Escape => {
                if s.lightbox.compare.is_some() {
                    s.lightbox.compare = None;
                } else if s.lightbox.zoom.owns_escape() {
                    s.lightbox.zoom.fit(tx);
                } else {
                    s.close_lightbox();
                }
                return true;
            }
            Key::Left => {
                s.step_lightbox(-1);
                return true;
            }
            Key::Right => {
                s.step_lightbox(1);
                return true;
            }
            Key::Text(t) if t == " " && !e.mods.cmd && !e.mods.ctrl && !e.mods.alt && s.lightbox.videos.contains_key(&id) => {
                s.toggle_video(id);
                return true;
            }
            _ => {}
        }
    }
    if s.search.palette_open {
        match e.key {
            Key::Escape => {
                s.close_palette();
                return true;
            }
            Key::Up => {
                chrome::move_palette(s, -1, tx);
                return true;
            }
            Key::Down => {
                chrome::move_palette(s, 1, tx);
                return true;
            }
            Key::Enter => {
                chrome::run_palette(s, tx);
                return true;
            }
            _ => {}
        }
    }
    if matches!(e.key, Key::Escape) && escape(s, tx) {
        return true;
    }

    if !s.is_typing()
        && s.lightbox.open.is_none()
        && !s.nav.settings_open
        && s.nav.delete_confirm.is_none()
        && !s.nav.menu_open
        && !s.curator.picker_open
        && s.nav.orb_menu.is_none()
        && s.nav.post_menu.is_none()
        && !s.notebook.action_menu_open
        && !e.mods.cmd
        && !e.mods.ctrl
        && !e.mods.alt
    {
        let key_ch = match &e.key {
            Key::Text(t) => t.chars().next(),
            _ => None,
        };
        if let Some(pid) = s.nav.open {
            if s.nav.feed_for == Some(pid) {
                let ids: Vec<i64> = feed::visible_feed(s).into_iter().map(|u| u.id).collect();
                let current = s.nav.feed_selected.filter(|id| ids.contains(id));
                match (&e.key, key_ch) {
                    (Key::Down, _) | (_, Some('j')) => {
                        s.nav.feed_selected = step_selection(&ids, current, 1);
                        if let Some(uid) = s.nav.feed_selected {
                            tx.scroll_into_view(format!("u-{uid}"));
                        }
                        return true;
                    }
                    (Key::Up, _) | (_, Some('k')) => {
                        s.nav.feed_selected = step_selection(&ids, current, -1);
                        if let Some(uid) = s.nav.feed_selected {
                            tx.scroll_into_view(format!("u-{uid}"));
                        }
                        return true;
                    }
                    (_, Some('r')) => {
                        if let Some(uid) = current.or_else(|| ids.first().copied()) {
                            s.start_reply(uid, tx);
                            return true;
                        }
                    }
                    (_, Some('e')) => {
                        if let Some(uid) = current.or_else(|| ids.first().copied()) {
                            s.start_edit_update(uid, tx);
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        } else if s.nav.tab == Tab::Feed {
            let visible = s.filtered_timeline();
            let ids: Vec<i64> = visible.iter().map(|(u, _)| u.id).collect();
            let current = s.nav.timeline_selected.filter(|id| ids.contains(id));
            match (&e.key, key_ch) {
                (Key::Down, _) | (_, Some('j')) => {
                    s.nav.timeline_selected = step_selection(&ids, current, 1);
                    if let Some(uid) = s.nav.timeline_selected {
                        tx.scroll_into_view(format!("t-{uid}"));
                    }
                    return true;
                }
                (Key::Up, _) | (_, Some('k')) => {
                    s.nav.timeline_selected = step_selection(&ids, current, -1);
                    if let Some(uid) = s.nav.timeline_selected {
                        tx.scroll_into_view(format!("t-{uid}"));
                    }
                    return true;
                }
                (Key::Enter, _) => {
                    if let Some(uid) = current
                        && let Some((_, sum)) = visible.iter().find(|(u, _)| u.id == uid)
                    {
                        s.open_project_at(sum.project.id, Some(uid));
                        return true;
                    }
                }
                (_, Some('m')) => {
                    if let Some(uid) = current
                        && let Some((_, sum)) = visible.iter().find(|(u, _)| u.id == uid)
                    {
                        s.mark_seen(sum.project.id);
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HomeFilter;

    fn pressed() -> rune::PointerPress {
        rune::PointerPress { x: 8.0, y: 12.0 }
    }

    #[test]
    fn escape_closes_the_delete_confirm_before_the_menu() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.nav.delete_confirm = Some(3);
        s.nav.menu_open = true;

        assert!(escape(&mut s, &mut tx));
        assert_eq!(s.nav.delete_confirm, None);
        assert!(s.nav.menu_open);

        assert!(escape(&mut s, &mut tx));
        assert!(!s.nav.menu_open);
    }

    #[test]
    fn escape_closes_the_post_menu_before_settings() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.nav.post_menu = Some(4);
        s.nav.settings_open = true;

        assert!(escape(&mut s, &mut tx));
        assert_eq!(s.nav.post_menu, None);
        assert!(s.nav.settings_open);
    }

    #[test]
    fn escape_closes_settings_before_the_open_project() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.nav.settings_open = true;
        s.nav.open = Some(7);

        assert!(escape(&mut s, &mut tx));
        assert!(!s.nav.settings_open);
        assert_eq!(s.nav.open, Some(7));
    }

    #[test]
    fn escape_closes_an_update_editor_before_the_open_project() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.editors.editing_update = Some(11);
        s.nav.open = Some(7);

        assert!(escape(&mut s, &mut tx));
        assert_eq!(s.editors.editing_update, None);
        assert_eq!(s.nav.open, Some(7));
    }

    #[test]
    fn escape_clears_the_feed_search_before_the_filter() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.search.feed = rune::TextEdit::new("curator");
        s.nav.home_filter = HomeFilter::NeedsYou;

        assert!(escape(&mut s, &mut tx));
        assert!(s.search.feed.text.is_empty());
        assert_eq!(s.nav.home_filter, HomeFilter::NeedsYou);

        assert!(escape(&mut s, &mut tx));
        assert_eq!(s.nav.home_filter, HomeFilter::All);
    }

    #[test]
    fn escape_leaves_the_page_alone_when_nothing_is_open() {
        let mut s = State::new();
        let mut tx = Tx::default();

        assert!(!escape(&mut s, &mut tx));
    }

    #[test]
    fn dismissed_menus_leave_nothing_for_escape_to_close() {
        let mut s = State::new();
        let mut tx = Tx::default();
        s.nav.menu_open = true;
        s.nav.post_menu = Some(4);
        s.nav.orb_menu = Some((7, pressed()));

        s.dismiss_menus();

        assert!(!escape(&mut s, &mut tx));
    }
}
