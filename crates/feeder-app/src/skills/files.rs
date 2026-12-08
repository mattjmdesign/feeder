use feeder_core::skills::{SKILL_FILE, SkillFile};
use rune::{El, Key, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, FileNode, FileTree, Kit, Placement, Popover, TextInput, Tree, TreeItem, TreeModel, TreeStyle,
    natural_cmp,
};

use crate::State;
use crate::style::{self, Palette};

const TREE_KEY: &str = "skill-file-tree";
const SEARCH_KEY: &str = "skill-file-search";
const TRIGGER_KEY: &str = "skill-files-trigger";
const ROW_HEIGHT: f32 = 27.0;
const MAX_VISIBLE_ROWS: usize = 9;

#[derive(Default)]
pub(super) struct FileBrowser {
    pub(super) open: bool,
    pub(super) query: TextEdit,
    tree: TreeModel<FileNode<()>>,
}

impl FileBrowser {
    fn show(&mut self, files: &[SkillFile], current: &str, tx: &mut Tx) {
        self.tree = FileTree::new().key(TREE_KEY).build(files.iter().map(|file| (file.path.as_str(), ())));
        self.tree.sort_by(|a, b| {
            (a.path != SKILL_FILE).cmp(&(b.path != SKILL_FILE)).then_with(|| b.dir.cmp(&a.dir)).then_with(|| natural_cmp(&a.name, &b.name))
        });
        self.tree.reveal(current, tx);
        self.open = true;
        tx.focus_when_shown(SEARCH_KEY, false);
    }

    pub(super) fn close(&mut self) -> bool {
        if !self.open {
            return false;
        }
        self.open = false;
        self.query = TextEdit::new("");
        true
    }

    fn filter(&mut self) {
        let terms: Vec<String> = self.query.text.split_whitespace().map(str::to_lowercase).collect();
        if terms.is_empty() {
            self.tree.clear_filter();
            return;
        }
        self.tree.filter(|node| {
            if node.dir {
                return false;
            }
            let path = node.path.to_lowercase();
            terms.iter().all(|term| path.contains(term))
        });
    }

    fn selected_file(&self) -> Option<&str> {
        let index = self.tree.visible_row(self.tree.cursor()?)?;
        let (node, _) = self.tree.row(index)?;
        (!node.dir).then_some(node.path.as_str())
    }

    fn only_result(&self) -> Option<&str> {
        if !self.tree.is_filtering() {
            return None;
        }
        let mut results = (0..self.tree.visible_len()).filter_map(|i| {
            let (node, _) = self.tree.row(i)?;
            (!node.dir).then_some(node.path.as_str())
        });
        let first = results.next()?;
        results.next().is_none().then_some(first)
    }
}

fn toggle(s: &mut State, tx: &mut Tx) {
    let sk = &mut s.skills;
    if !sk.file_browser.close()
        && let Some(detail) = &sk.detail
        && sk.open.as_deref() == Some(detail.name.as_str())
    {
        sk.file_browser.show(&detail.files, &sk.active_file, tx);
    }
}

fn open_selected(s: &mut State, path: &str, tx: &mut Tx) {
    s.skills_open_file(path);
    tx.return_focus(TRIGGER_KEY, true);
}

pub(super) fn picker(s: &State, k: &Kit, p: &Palette, layer: &mut Vec<El>) -> Option<El> {
    let detail = s.skills.detail.as_ref()?;
    if s.skills.open.as_deref() != Some(detail.name.as_str()) || detail.files.len() <= 1 {
        return None;
    }
    let browser = &s.skills.file_browser;
    let button = Button::new("Files")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press_tx(toggle)
        .expanded(browser.open)
        .build(k)
        .key(TRIGGER_KEY);
    let popover = Popover::new("skill-file-browser")
        .trigger(button)
        .label("Skill files")
        .placement(Placement::BottomStart)
        .open(browser.open)
        .on_close(|s: &mut State| {
            s.skills.file_browser.close();
        });
    let popover = if browser.open { popover.child(picker_body(s, k, p)) } else { popover };
    Some(popover.build(k, layer))
}

fn picker_body(s: &State, k: &Kit, p: &Palette) -> El {
    let browser = &s.skills.file_browser;
    let mut search = TextInput::new(&browser.query)
        .placeholder("Search files")
        .label("Search files")
        .leading_icon(k.glyph.search)
        .width(None)
        .on_edit(|s: &mut State| &mut s.skills.file_browser.query)
        .on_change(|s: &mut State, _| s.skills.file_browser.filter())
        .on_key(|s: &mut State, event, tx| match event.key {
            Key::Escape => {
                s.skills.file_browser.close();
                tx.return_focus(TRIGGER_KEY, true);
                true
            }
            Key::Down => {
                if s.skills.file_browser.tree.visible_len() > 0 {
                    tx.focus(TREE_KEY, true);
                }
                true
            }
            Key::Enter => {
                if let Some(path) = s.skills.file_browser.only_result().map(str::to_owned) {
                    open_selected(s, &path, tx);
                    true
                } else if s.skills.file_browser.tree.visible_len() > 0 {
                    tx.focus(TREE_KEY, true);
                    true
                } else {
                    false
                }
            }
            _ => false,
        });
    if !browser.query.text.is_empty() {
        search = search.clear_button();
    }
    let visible = browser.tree.visible_len();
    let results = if visible == 0 {
        col().w_full().py(12.0).child(text("No matching files.").font(style::META).color(p.text_2))
    } else {
        let mut tree_style = TreeStyle::from_kit(k).chevron_only_folders(true);
        tree_style.row_height = ROW_HEIGHT;
        Tree::new(|s: &State| &s.skills.file_browser.tree, |s: &mut State| &mut s.skills.file_browser.tree, FileNode::label)
            .name("Skill files")
            .style(tree_style)
            .row(TreeItem::file)
            .on_open(open_selected)
            .build(s, k)
            .h(ROW_HEIGHT * visible.min(MAX_VISIBLE_ROWS) as f32)
            .shrink()
            .min_h(0.0)
    };
    let selection = browser.selected_file().or_else(|| browser.only_result());
    let open = Button::new("Open File")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(selection.is_none())
        .on_press_tx(|s: &mut State, tx| {
            let browser = &s.skills.file_browser;
            if let Some(path) = browser.selected_file().or_else(|| browser.only_result()).map(str::to_owned) {
                open_selected(s, &path, tx);
            }
        })
        .build(k)
        .key("skill-file-open");
    let selected_path = selection.map(|path| {
        text(path.to_string())
            .font(style::PATH)
            .color(p.text_3)
            .truncate()
            .help_when_truncated(path.to_string())
            .min_w(0.0)
            .grow(1.0)
            .shrink()
    });
    col()
        .w(296.0)
        .shrink()
        .min_h(0.0)
        .gap(8.0)
        .child(search.build(k).key(SEARCH_KEY))
        .child(results)
        .child(row().w_full().gap(8.0).center_y().child(selected_path.unwrap_or_else(spacer)).child(open))
        .on_key(|s: &mut State, event, tx| {
            if matches!(event.key, Key::Escape) && s.skills.file_browser.close() {
                tx.return_focus(TRIGGER_KEY, true);
                true
            } else {
                false
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_nested_paths_and_only_opens_unambiguous_results() {
        let mut browser = FileBrowser {
            tree: FileTree::new().build([(SKILL_FILE, ()), ("examples/charts/index.tsx", ()), ("examples/tables/index.tsx", ())]),
            ..Default::default()
        };
        browser.query.text = "index.tsx".to_string();
        browser.filter();
        assert_eq!(browser.only_result(), None);
        browser.query.text = "CHARTS index.tsx".to_string();
        browser.filter();
        assert_eq!(browser.only_result(), Some("examples/charts/index.tsx"));
        browser.query.text = "not-found".to_string();
        browser.filter();
        assert_eq!(browser.tree.visible_len(), 0);
    }
}
