use std::path::Path;

use feeder_core::setup::{self, Tool};
use feeder_core::{Standing, Theme, ago};
use rune::{
    ClipboardImage, Cursor, Drag, El, Icon, Key, KeyEvent, ScrollSpec, SurfaceFit, TextEdit, Transition, Tx, col, el, oklch, row, text,
    text_input,
};
use rune_kit::search::Fold;
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, Menu, MenuItem, Placement, Preview, SegmentedControl, Switch, TextInput, Toast, ToastEvent,
    Toolbar, scroll_bar,
};

use crate::connect::{CliStatus, Link, ToolAction};
use crate::style::{self, Palette};
use crate::widgets::{SettingsPage, bar_button, curator_button, open_agent_setup, reveal_path};
use crate::{CopyTarget, State, Tab, ToastItem, ToastKind, agents, curator_settings, feed, orb};

static PLUS_ICON: Icon = Icon {
    name: "feeder-plus",
    view: 20.0,
    body: r#"<rect x="5" y="9.4" width="10" height="1.2" rx="0.6" fill="currentColor"/><rect x="9.4" y="5" width="1.2" height="10" rx="0.6" fill="currentColor"/>"#,
};

static GEAR_ICON: Icon = Icon {
    name: "feeder-gear",
    view: 24.0,
    body: r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linejoin="round"/><circle cx="12" cy="12" r="3" stroke="currentColor" stroke-width="1.6" fill="none"/>"#,
};

pub fn bar(s: &State, p: &Palette, k: &Kit, inset: f32, leading: El, trailing: Option<El>) -> El {
    let mut toolbar = Toolbar::new().leading(row().pl(inset.max(0.0)).center_y().child(leading));
    if let Some(t) = trailing {
        toolbar = toolbar.trailing(t);
    }
    toolbar.trailing(curator_button(s, p, k)).build(k).key("bar")
}

pub fn settings_corner(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    el().key("settings-corner").pin(Some(12.0), None, None, Some(10.0)).child(menu(s, p, k, layer))
}

fn load_clipboard_image(path: &Path) -> Result<ClipboardImage, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read image: {e}"))?;
    if let Some(img) = ClipboardImage::from_png(bytes) {
        return Ok(img);
    }
    #[cfg(target_os = "macos")]
    {
        static NEXT_CLIP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = NEXT_CLIP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("feeder-clip-{}-{n}.png", std::process::id()));
        let status = std::process::Command::new("/usr/bin/sips")
            .args(["-s", "format", "png"])
            .arg(path)
            .arg("--out")
            .arg(&tmp)
            .output()
            .map_err(|e| format!("Couldn't convert image: {e}"))?;
        let png = std::fs::read(&tmp);
        let _ = std::fs::remove_file(&tmp);
        if !status.status.success() {
            return Err("Couldn't convert image to PNG".into());
        }
        let png = png.map_err(|e| format!("Couldn't read converted PNG: {e}"))?;
        ClipboardImage::from_png(png).ok_or_else(|| "Image is too large or not valid PNG".to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("Only PNG images can be copied on this platform".into())
    }
}

fn start_copy_image_to_clipboard(s: &mut State, path: std::path::PathBuf) {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = s.wake.clone();
    s.clipboard_image_rx = Some(rx);
    if std::thread::Builder::new()
        .name("feeder-copy-image".into())
        .spawn(move || {
            let _ = tx.send(load_clipboard_image(&path));
            if let Some(wake) = wake {
                wake();
            }
        })
        .is_err()
    {
        s.clipboard_image_rx = None;
        s.push_toast(
            "copy-image-err",
            ToastItem {
                title: "Couldn't copy image".into(),
                description: Some("Couldn't start image conversion.".into()),
                kind: ToastKind::Error,
            },
            Some(4.0),
        );
    }
}

pub fn menu(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) -> El {
    let label = if s.nav.open.is_some() { "Project actions and settings" } else { "Settings and more" };
    let trigger = row()
        .key("menu-button")
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(30.0, 28.0)
        .center()
        .radius(8.0)
        .hover(p.hover)
        .fill(if s.nav.menu_open { p.hover } else { p.hover.alpha(0.0) })
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.nav.menu_open = !s.nav.menu_open)
        .child(rune::icon(&GEAR_ICON, 16.0).color(p.text_2));
    let archived_count = s.projects.iter().filter(|p| p.project.archived).count();
    let unseen_count = s.unseen_count();
    let mut m = Menu::new("main-menu")
        .trigger(trigger)
        .open(s.nav.menu_open)
        .placement(Placement::TopStart)
        .min_width(236.0)
        .on_close(|s: &mut State| s.nav.menu_open = false);
    m = m.item(MenuItem::new("Quick Jump…").shortcut("⌘K").on_select_tx(|s: &mut State, tx: &mut Tx| s.open_palette(tx))).item(
        MenuItem::new("Settings…").shortcut("⌘,").on_select(|s: &mut State| {
            s.nav.menu_open = false;
            s.nav.settings_open = true;
        }),
    );
    if unseen_count > 0 {
        m = m.item(MenuItem::new(format!("Mark All Read ({unseen_count})")).on_select(|s: &mut State| {
            s.nav.menu_open = false;
            s.mark_all_seen();
        }));
    }
    if archived_count > 0 {
        let label = if s.nav.show_archived { "Hide Archived Projects".to_string() } else { format!("Show Archived ({archived_count})") };
        m = m.item(MenuItem::new(label).on_select_tx(|s: &mut State, tx: &mut Tx| {
            s.nav.show_archived = !s.nav.show_archived;
            s.feed_pane.set_open(true);
            s.select_tab(Tab::Feed, tx);
        }));
    }
    m.item(MenuItem::new("Connect Agents…").on_select_tx(|s: &mut State, tx: &mut Tx| {
        s.nav.menu_open = false;
        open_agent_setup(s, tx);
    }))
    .item(MenuItem::new("Show Data in Finder").on_select(|s: &mut State| {
        s.nav.menu_open = false;
        reveal_path(&feeder_core::data_dir());
    }))
    .separator()
    .item(MenuItem::new("Quit Feeder").shortcut("⌘Q").on_select_tx(|_: &mut State, tx: &mut Tx| tx.quit()))
    .build(k, layer)
}

fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let mins = total / 60;
    let rem = total % 60;
    format!("{mins}:{rem:02}")
}

pub fn lightbox(s: &State, inset: f32, p: &Palette, k: &Kit, reduced_motion: bool) -> Option<El> {
    let id = s.lightbox.open?;
    let found = s.find_media(id);
    let media_path = found.as_ref().and_then(|(_, idx, slides)| slides.get(*idx).map(|m| m.path.clone()));
    let carousel_slides = found.as_ref().map_or_default(|(_, _, slides)| slides.clone());
    let caption = found.as_ref().map_or_default(|(u, idx, slides)| {
        let proj = s.summary(u.project_id).map_or("Project", |sum| sum.project.name.as_str());
        let branch = u.branch.as_deref().map_or_default(|b| format!(" · {b}"));
        let slide = if slides.len() > 1 { format!(" · Slide {} of {}", idx + 1, slides.len()) } else { String::new() };
        format!("{proj} · {} · {}{branch}{slide}", u.agent, ago(u.created_at, s.now))
    });
    let strip = lightbox_filmstrip(s, p, id, &carousel_slides);

    let ids = s.lightbox_ids();
    let pos = ids.iter().position(|&x| x == id).unwrap_or(0);
    let total = ids.len();

    let backdrop = if p.dark { oklch(0.0, 0.0, 0.0).alpha(0.88) } else { oklch(0.0, 0.0, 0.0).alpha(0.72) };

    if let Some(player) = s.lightbox.videos.get(&id) {
        let (vw, vh) = player.natural_size().unwrap_or((1280, 720));
        let max_w = (s.window_size[0] - 120.0).max(280.0);
        let max_h = (s.window_size[1] - 190.0).max(220.0);
        let scale = (max_w / vw.max(1) as f32).min(max_h / vh.max(1) as f32).min(1.0);
        let box_w = (vw.max(1) as f32 * scale).max(240.0);
        let box_h = (vh.max(1) as f32 * scale).max(160.0);
        let playing = player.is_playing();
        let dur = player.duration().filter(|d| d.is_finite() && *d > 0.0);
        let cur = player.time().max(0.0);
        let frac = dur.map_or(0.0, |d| (cur / d).clamp(0.0, 1.0) as f32);
        let timecode = match dur {
            Some(d) => format!("{} / {}", format_duration(cur.min(d)), format_duration(d)),
            None => format_duration(cur),
        };
        let vid_el = el()
            .key(format!("lightbox-vid-{id}"))
            .w(box_w)
            .h(box_h)
            .radius(12.0)
            .border(1.0, p.hairline)
            .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.65 } else { 0.30 }))
            .video(player, SurfaceFit::Fit)
            .on_press(move |s: &mut State| s.toggle_video(id));

        let mut track = row().key("lightbox-vid-track").w_full().h(16.0).center_y();
        if frac > 0.001 {
            track = track.child(el().grow(frac).h(4.0).radius(2.0).fill(p.text));
        }
        track = track.child(el().size(10.0, 10.0).radius(5.0).fill(p.text).border(1.5, p.card));
        if 1.0 - frac > 0.001 {
            track = track.child(el().grow(1.0 - frac).h(4.0).radius(2.0).fill(p.hairline));
        }

        let scrub = row()
            .key("lightbox-vid-scrub")
            .grow(1.0)
            .min_w(0.0)
            .h(24.0)
            .center_y()
            .cursor(if dur.is_some() { Cursor::Pointer } else { Cursor::Default })
            .on_drag(move |s: &mut State, d: &mut Drag, _| {
                if d.w > 0.0
                    && let Some(player) = s.lightbox.videos.get(&id)
                    && let Some(d_sec) = player.duration().filter(|v| v.is_finite() && *v > 0.0)
                {
                    let target = (d.x / d.w).clamp(0.0, 1.0) as f64 * d_sec;
                    player.seek(target);
                }
            })
            .child(track);

        let controls = row()
            .key("lightbox-vid-controls")
            .w(box_w)
            .h(38.0)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(10.0)
            .fill(p.card.alpha(0.94))
            .border(1.0, p.hairline)
            .child(
                bar_button("lightbox-vid-play", if playing { "Pause" } else { "Play" }, p)
                    .on_press(move |s: &mut State| s.toggle_video(id)),
            )
            .child(scrub)
            .child(text(timecode).font(style::META).color(p.text_2));

        let mut top = lightbox_top_chrome(inset, p, &caption, pos, total, false, None);
        if let Some(path) = media_path {
            top = top.child(
                bar_button("lightbox-open", "Show in Finder", p)
                    .fill(p.card)
                    .border(1.0, p.hairline)
                    .on_press(move |_: &mut State| reveal_path(&path)),
            );
        }
        top = top.child(
            bar_button("lightbox-close", "×", p)
                .fill(p.card)
                .border(1.0, p.hairline)
                .label("Close preview")
                .on_press(|s: &mut State| s.close_lightbox()),
        );

        let mut scrim = el()
            .key("lightbox-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(backdrop)
            .center()
            .transition(Transition::opacity())
            .on_press(|s: &mut State| s.close_lightbox())
            .child(col().gap(10.0).items_center().on_press(|_: &mut State| {}).child(vid_el).child(controls))
            .child(top);
        if let Some(strip) = strip {
            scrim = scrim.child(strip);
        }
        return Some(scrim);
    }

    let Some((img, [w, h])) = s.lightbox.shots.get(&id).and_then(|img| Some((img, img.size()?))) else {
        let err = s.lightbox.shots.get(&id).and_then(rune::Image::error);
        let mut top = lightbox_top_chrome(inset, p, &caption, pos, total, false, None);
        if err.is_some()
            && let Some(path) = media_path.clone()
        {
            top = top.child(
                bar_button("lightbox-open", "Show in Finder", p)
                    .fill(p.card)
                    .border(1.0, p.hairline)
                    .on_press(move |_: &mut State| reveal_path(&path)),
            );
        }
        top = top.child(
            bar_button("lightbox-close", "×", p)
                .fill(p.card)
                .border(1.0, p.hairline)
                .label("Close preview")
                .on_press(|s: &mut State| s.close_lightbox()),
        );
        let msg = match err {
            Some(e) => format!("Couldn’t load image: {e}"),
            None => "Loading…".to_string(),
        };
        let mut center = col().gap(10.0).items_center().child(text(msg).font(style::META).color(p.text_2));
        if err.is_some()
            && let Some(path) = media_path
        {
            center = center.child(
                bar_button("lightbox-err-reveal", "Show in Finder", p)
                    .border(1.0, p.hairline)
                    .on_press(move |_: &mut State| reveal_path(&path)),
            );
        }
        let mut scrim = el()
            .key("lightbox-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(backdrop)
            .center()
            .on_press(|s: &mut State| s.close_lightbox())
            .child(el().px(18.0).py(12.0).radius(10.0).fill(p.card).border(1.0, p.hairline).on_press(|_: &mut State| {}).child(center))
            .child(top);
        if let Some(strip) = strip {
            scrim = scrim.child(strip);
        }
        return Some(scrim);
    };

    let compare_target = s.lightbox.compare.filter(|&cid| cid != id);

    let can_compare = ids
        .iter()
        .filter(|&&x| s.find_media(x).and_then(|(_, i, slides)| slides.get(i).map(crate::MediaSlide::is_image)).unwrap_or(false))
        .take(2)
        .count()
        >= 2;

    let mut top = lightbox_top_chrome(inset, p, &caption, pos, total, can_compare, compare_target);
    if let Some(path) = media_path {
        let copy_label = if s.is_copied(CopyTarget::LightboxImage) { "Copied" } else { "Copy Image" };
        top = top.child(
            bar_button("lightbox-copy-image", copy_label, p)
                .fill(p.card)
                .border(1.0, p.hairline)
                .label("Copy screenshot image")
                .on_press(move |s: &mut State| start_copy_image_to_clipboard(s, path.clone())),
        );
    }

    if let Some(compare_id) = compare_target
        && let Some((before_id, after_id)) = s.lightbox_compare_pair(id, compare_id)
        && let (Some(before_img), Some(after_img)) = (s.lightbox.shots.get(&before_id), s.lightbox.shots.get(&after_id))
    {
        let [aw, ah] = after_img.size().unwrap_or([w, h]);
        let max_w = (s.window_size[0] - 120.0).max(280.0);
        let max_h = (s.window_size[1] - 140.0).max(220.0);
        let scale = (max_w / aw.max(1) as f32).min(max_h / ah.max(1) as f32).min(1.0);
        let box_w = (aw.max(1) as f32 * scale).max(240.0);
        let box_h = (ah.max(1) as f32 * scale).max(160.0);
        let split = s.lightbox.split.clamp(0.02, 0.98);
        let left_w = box_w * split;

        let pill = |label: &str| {
            el().px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(oklch(0.10, 0.0, 0.0).alpha(0.75))
                .border(1.0, oklch(1.0, 0.0, 0.0).alpha(0.18))
                .child(text(label.to_string()).font(style::META).color(oklch(0.96, 0.0, 0.0)))
        };

        let compare_box = el()
            .key("lightbox-compare-box")
            .w(box_w)
            .h(box_h)
            .radius(12.0)
            .clip_rounded(12.0)
            .border(1.0, p.hairline)
            .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.65 } else { 0.30 }))
            .cursor(Cursor::Grab)
            .on_drag(|s: &mut State, d: &mut Drag, _| {
                if d.w > 0.0 {
                    s.lightbox.split = (d.x / d.w).clamp(0.02, 0.98);
                }
            })
            .on_press(|_: &mut State| {})
            .child(el().w(box_w).h(box_h).pixels_fit(before_img.pixels(), SurfaceFit::Fit))
            .child(
                el().absolute(0.0, 0.0)
                    .w(left_w)
                    .h(box_h)
                    .clip_rounded(0.0)
                    .child(el().w(box_w).h(box_h).pixels_fit(after_img.pixels(), SurfaceFit::Fit)),
            )
            .child(el().absolute(left_w - 1.0, 0.0).w(2.0).h(box_h).fill(oklch(1.0, 0.0, 0.0).alpha(0.92)))
            .child(
                el().absolute(left_w - 13.0, box_h * 0.5 - 13.0)
                    .size(26.0, 26.0)
                    .radius(13.0)
                    .fill(oklch(0.14, 0.0, 0.0).alpha(0.92))
                    .border(1.5, oklch(1.0, 0.0, 0.0).alpha(0.9))
                    .center()
                    .child(text("↔").font(style::META).color(oklch(0.98, 0.0, 0.0))),
            )
            .child(el().absolute(12.0, 12.0).child(pill("After")))
            .child(el().pin(None, Some(12.0), Some(12.0), None).child(pill("Before")));

        top = top.child(
            bar_button("lightbox-close", "×", p)
                .fill(p.card)
                .border(1.0, p.hairline)
                .label("Close preview")
                .on_press(|s: &mut State| s.close_lightbox()),
        );

        return Some(
            el().key("lightbox-scrim")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(backdrop)
                .center()
                .transition(Transition::opacity())
                .on_press(|s: &mut State| s.close_lightbox())
                .child(compare_box)
                .child(top),
        );
    }

    let img_el = el()
        .key(format!("lightbox-img-{id}"))
        .border(1.0, p.hairline)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.65 } else { 0.30 }))
        .pixels_fit(img.pixels(), SurfaceFit::Fit);

    let preview = Preview::new(|s: &mut State| &mut s.lightbox.zoom, [w.max(1) as f32, h.max(1) as f32], img_el)
        .icons(k.glyph.dash, &PLUS_ICON)
        .on_close(|s: &mut State, _| s.close_lightbox())
        .build(&s.lightbox.zoom, k, s.window_size, reduced_motion);

    let mut scrim = el()
        .key("lightbox-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(backdrop)
        .transition(Transition::opacity())
        .child(preview)
        .child(top);
    if let Some(strip) = strip {
        scrim = scrim.child(strip);
    }
    Some(scrim)
}

fn lightbox_filmstrip(s: &State, p: &Palette, active_id: i64, slides: &[crate::MediaSlide]) -> Option<El> {
    if slides.len() <= 1 {
        return None;
    }
    let mut strip = row()
        .key("lightbox-filmstrip")
        .px(8.0)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .radius(12.0)
        .fill(p.card.alpha(0.92))
        .border(1.0, p.hairline)
        .on_press(|_: &mut State| {});
    for (idx, slide) in slides.iter().enumerate() {
        let mid = slide.id;
        let active = mid == active_id;
        let border = if active { p.text } else { p.hairline };
        let thumb_w = 54.0;
        let thumb_h = 36.0;
        let inner = if let Some(img) = s.lightbox.shots.get(&mid) {
            el().w(thumb_w).h(thumb_h).pixels_fit(img.pixels(), SurfaceFit::Fill)
        } else if s.lightbox.videos.contains_key(&mid) {
            el().w(thumb_w).h(thumb_h).fill(p.hover).center().child(text("▶").font(style::META).color(p.text_2))
        } else {
            el().w(thumb_w).h(thumb_h).fill(p.hover).center().child(text(format!("{}", idx + 1)).font(style::META).color(p.text_3))
        };
        strip = strip.child(
            el().key(format!("lb-thumb-{mid}"))
                .role("button")
                .label(format!("Slide {}", idx + 1))
                .focusable(true)
                .w(thumb_w)
                .h(thumb_h)
                .radius(6.0)
                .border(if active { 2.0 } else { 1.0 }, border)
                .opacity(if active { 1.0 } else { 0.68 })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| s.select_lightbox(mid))
                .child(inner),
        );
    }
    Some(row().key("lightbox-filmstrip-wrap").pin(Some(16.0), None, Some(16.0), Some(18.0)).center().child(strip))
}

fn lightbox_top_chrome(
    inset: f32,
    p: &Palette,
    caption: &str,
    pos: usize,
    total: usize,
    can_compare: bool,
    compare_target: Option<i64>,
) -> El {
    let mut top = row().key("lightbox-top").pin(Some(inset.max(0.0) + 16.0), Some(12.0), Some(16.0), None).center_y().gap(8.0);
    if !caption.is_empty() {
        top = top.child(
            el().px(10.0)
                .py(5.0)
                .radius(8.0)
                .fill(p.card.alpha(0.94))
                .border(1.0, p.hairline)
                .child(text(caption.to_string()).font(style::META).color(p.text_2).truncate().max_w(420.0)),
        );
    }
    top = top.child(rune::spacer());
    if can_compare {
        let active = compare_target.is_some();
        top = top.child(
            bar_button("lightbox-compare", if active { "Exit Compare" } else { "Compare" }, p)
                .fill(p.card)
                .border(1.0, if active { p.text_2 } else { p.hairline })
                .label("Compare before and after screenshots")
                .on_press(|s: &mut State| s.toggle_lightbox_compare()),
        );
    }
    if total > 1 {
        top = top
            .child(
                bar_button("lightbox-prev", "‹", p)
                    .fill(p.card)
                    .border(1.0, p.hairline)
                    .label("Previous media")
                    .on_press(|s: &mut State| s.step_lightbox(-1)),
            )
            .child(
                el().px(8.0)
                    .py(5.0)
                    .radius(8.0)
                    .fill(p.card.alpha(0.94))
                    .border(1.0, p.hairline)
                    .child(text(format!("{} / {total}", pos + 1)).font(style::META).color(p.text_2)),
            )
            .child(
                bar_button("lightbox-next", "›", p)
                    .fill(p.card)
                    .border(1.0, p.hairline)
                    .label("Next media")
                    .on_press(|s: &mut State| s.step_lightbox(1)),
            );
    }
    top
}

#[derive(Clone)]
pub enum PaletteAction {
    Go(Tab),
    OpenProject(i64),
    OpenUpdate(i64, i64),
    OpenPage(i64),
    MarkAllRead,
    ToggleArchived,
    OpenSettings,
}

pub struct PaletteItem {
    pub action: PaletteAction,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<String>,
    pub project_id: Option<i64>,
    pub unseen: bool,
}

fn palette_page_ids(s: &State, q: &str, fold: &Fold) -> Vec<i64> {
    let pages_len = s.notebook.pages.len();
    let mut cache = s.search.palette_pages.borrow_mut();
    if !cache.as_ref().is_some_and(|(query, len, _)| query == q && *len == pages_len) {
        let ids = s
            .notebook
            .pages
            .iter()
            .filter(|pg| {
                !pg.is_archived()
                    && (fold.contains(&pg.title, q)
                        || fold.contains(&pg.body, q)
                        || fold.contains(&pg.topic, q)
                        || fold.contains(&feeder_core::topic_label(&pg.topic), q)
                        || pg.tags.iter().any(|t| fold.contains(t, q)))
            })
            .take(4)
            .map(|pg| pg.id)
            .collect();
        *cache = Some((q.to_string(), pages_len, ids));
    }
    cache.as_ref().map_or_else(Vec::new, |(_, _, ids)| ids.clone())
}

pub fn palette_items(s: &State) -> Vec<PaletteItem> {
    let fold = Fold::default();
    let q = s.search.palette_query.text.trim();
    let mut items = Vec::new();
    for sum in &s.projects {
        let name = &sum.project.name;
        let folder = sum.project.folder().unwrap_or_default();
        if !q.is_empty() && !fold.contains(name, q) && !fold.contains(&folder, q) {
            continue;
        }
        let subtitle = match (sum.last_at, &sum.last_agent) {
            (Some(at), Some(agent)) => format!("{agent} · {}", ago(at, s.now)),
            _ => "No updates yet".into(),
        };
        let badge = if sum.needs_you {
            Some("Needs you".into())
        } else if sum.active_pulse.is_some() {
            Some("Working".into())
        } else if sum.project.archived {
            Some("Archived".into())
        } else if sum.project.pinned {
            Some("Pinned".into())
        } else {
            None
        };
        items.push(PaletteItem {
            action: PaletteAction::OpenProject(sum.project.id),
            title: name.clone(),
            subtitle,
            badge,
            project_id: Some(sum.project.id),
            unseen: sum.unseen(),
        });
    }
    let mut commands: Vec<(PaletteAction, String, String)> =
        [Tab::Progress, Tab::Feed, Tab::Tasks, Tab::Calendar, Tab::Notebook, Tab::Skills, Tab::Curator]
            .into_iter()
            .map(|tab| {
                let subtitle = match tab.shortcut_label() {
                    Some(shortcut) => format!("{} · {shortcut}", tab.palette_subtitle()),
                    None => tab.palette_subtitle().to_string(),
                };
                (PaletteAction::Go(tab), format!("Go to {}", tab.label()), subtitle)
            })
            .collect();
    commands.extend([
        (PaletteAction::MarkAllRead, "Mark All Read".to_string(), "Clear unseen project dots".to_string()),
        (
            PaletteAction::ToggleArchived,
            if s.nav.show_archived { "Hide Archived Projects" } else { "Show Archived Projects" }.to_string(),
            "Toggle archived projects in Feed sidebar".to_string(),
        ),
        (PaletteAction::OpenSettings, "Open Settings".to_string(), "Appearance, notifications, agent setup · ⌘,".to_string()),
    ]);
    for (action, title, subtitle) in commands {
        if matches!(action, PaletteAction::MarkAllRead) && s.unseen_count() == 0 {
            continue;
        }
        if matches!(action, PaletteAction::ToggleArchived) && !s.projects.iter().any(|p| p.project.archived) {
            continue;
        }
        if !q.is_empty() && !fold.contains(&title, q) && !fold.contains(&subtitle, q) {
            continue;
        }
        items.push(PaletteItem { action, title, subtitle, badge: None, project_id: None, unseen: false });
    }
    if !q.is_empty() {
        for id in palette_page_ids(s, q, &fold) {
            let Some(pg) = s.notebook.pages.iter().find(|pg| pg.id == id) else { continue };
            items.push(PaletteItem {
                action: PaletteAction::OpenPage(pg.id),
                title: pg.title.clone(),
                subtitle: pg.excerpt(68),
                badge: Some(feeder_core::topic_label(&pg.topic)),
                project_id: pg.project_id,
                unseen: false,
            });
        }
    }
    if !q.is_empty() && s.search.snapshot_query == q {
        for u in s.search.hits.iter().take(5) {
            let proj = s.summary(u.project_id).map_or("Project", |sum| sum.project.name.as_str());
            let preview = feed::first_line(&u.body, 52);
            let subtitle = format!("{proj} · {} · {}", u.agent, ago(u.created_at, s.now));
            items.push(PaletteItem {
                action: PaletteAction::OpenUpdate(u.project_id, u.id),
                title: if preview.is_empty() { format!("Update #{}", u.id) } else { preview },
                subtitle,
                badge: u.branch.clone().or_else(|| Some("Update".into())),
                project_id: Some(u.project_id),
                unseen: false,
            });
        }
    }
    items
}

pub fn move_palette(s: &mut State, delta: isize, tx: &mut Tx) {
    let len = palette_items(s).len();
    if len == 0 {
        s.search.palette_index = 0;
        return;
    }
    s.search.palette_index = (s.search.palette_index.min(len - 1) as isize + delta).rem_euclid(len as isize) as usize;
    tx.scroll_into_view(format!("pal-{}", s.search.palette_index));
}

pub fn run_palette(s: &mut State, tx: &mut Tx) {
    let items = palette_items(s);
    if items.is_empty() {
        return;
    }
    let idx = s.search.palette_index.min(items.len() - 1);
    execute_palette_action(s, &items[idx].action, tx);
}

fn execute_palette_action(s: &mut State, action: &PaletteAction, tx: &mut Tx) {
    s.close_palette();
    match action {
        PaletteAction::Go(Tab::Curator) => s.open_curator(tx),
        PaletteAction::Go(tab) => s.select_tab(*tab, tx),
        PaletteAction::OpenProject(id) => s.open_project(*id),
        PaletteAction::OpenUpdate(pid, uid) => s.open_project_at(*pid, Some(*uid)),
        PaletteAction::OpenPage(id) => {
            s.select_tab(Tab::Notebook, tx);
            s.notebook_open_page(*id);
        }
        PaletteAction::MarkAllRead => s.mark_all_seen(),
        PaletteAction::ToggleArchived => {
            s.nav.show_archived = !s.nav.show_archived;
            s.feed_pane.set_open(true);
            s.select_tab(Tab::Feed, tx);
        }
        PaletteAction::OpenSettings => s.nav.settings_open = true,
    }
}

pub fn palette(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    if !s.search.palette_open {
        return None;
    }
    let items = palette_items(s);
    let selected = if items.is_empty() { 0 } else { s.search.palette_index.min(items.len() - 1) };

    let input = text_input(&s.search.palette_query, style::BODY)
        .key("palette-input")
        .label("Quick jump search")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.text)
        .caret(p.text, p.selection)
        .placeholder("Jump to a project, action, or past update…", p.text_3)
        .on_edit(|s: &mut State| {
            s.search.palette_index = 0;
            &mut s.search.palette_query
        })
        .on_submit(run_palette)
        .on_input_key(|s: &mut State, e: &KeyEvent, tx: &mut Tx| match e.key {
            Key::Escape => {
                s.close_palette();
                true
            }
            Key::Up => {
                move_palette(s, -1, tx);
                true
            }
            Key::Down => {
                move_palette(s, 1, tx);
                true
            }
            _ => false,
        });

    let input = if items.is_empty() { input } else { input.active_descendant(format!("pal-{selected}")) };

    let q = s.search.palette_query.text.trim();
    let searching = !q.is_empty() && s.search.snapshot_query != q;
    let item_count = items.len();
    let mut list = col().w_full().gap(2.0).padding(8.0).role("listbox").label("Results");
    if items.is_empty() {
        let msg = if searching { "Searching…" } else { "No matching projects, actions, or updates" };
        list = list.child(text(msg).font(style::META).color(p.text_3).padding(12.0));
    } else {
        for (i, item) in items.into_iter().enumerate() {
            let active = i == selected;
            let action = item.action.clone();
            let mut row_el = row()
                .key(format!("pal-{i}"))
                .role("option")
                .label(item.title.clone())
                .position_in_set(i + 1, item_count)
                .focus_selected(active)
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(if active { p.hover } else { p.card.alpha(0.0) })
                .hover(p.hover)
                .cursor(Cursor::Pointer)
                .on_press_tx(move |s: &mut State, tx| execute_palette_action(s, &action, tx));

            if let Some(pid) = item.project_id
                && let Some(sum) = s.summary(pid)
            {
                let sphere = orb::orb(&sum.project.orb, 20.0);
                row_el = row_el.child(if sum.project.archived { sphere.opacity(0.6) } else { sphere });
            } else {
                row_el = row_el.child(el().size(20.0, 20.0).center().child(el().size(5.0, 5.0).radius(2.5).fill(p.text_3)));
            }

            if item.unseen
                && let Some(pid) = item.project_id
                && let Some(sum) = s.summary(pid)
            {
                row_el = row_el.child(el().size(6.0, 6.0).radius(3.0).fill(orb::accent(&sum.project.orb)));
            }

            row_el = row_el.child(text(item.title).font(style::NAME).color(p.text).truncate().shrink()).child(rune::spacer());

            if let Some(badge) = item.badge {
                let badge_color = match badge.as_str() {
                    "Needs you" => p.amber,
                    "Working" => p.live,
                    _ => p.text_3,
                };
                row_el = row_el.child(
                    el().px(6.0)
                        .py(1.5)
                        .radius(5.0)
                        .border(1.0, if badge == "Needs you" || badge == "Working" { badge_color.alpha(0.4) } else { p.hairline })
                        .child(text(badge).font(style::META).color(badge_color).truncate().max_w(110.0)),
                );
            }
            row_el = row_el.child(text(item.subtitle).font(style::META).color(p.text_3).truncate());
            list = list.child(row_el);
        }
        if searching {
            list = list.child(row().w_full().px(10.0).py(6.0).child(text("Searching…").font(style::META).color(p.text_3)));
        }
    }

    let top_pad = (s.window_size[1] * 0.12).clamp(24.0, 96.0);
    let max_list_h = (s.window_size[1] - top_pad - 76.0).clamp(120.0, 380.0);
    let rows_total = item_count + usize::from(searching && item_count > 0);
    let list_h = if rows_total == 0 { 56.0 } else { (14.0 + rows_total as f32 * 38.0).min(max_list_h) };
    let list_viewport = col().w_full().grow(1.0).min_h(0.0).child(list).scroll(ScrollSpec { stick_bottom: false });
    let list_area = scroll_bar(k, "palette-scroll-area", "palette-list", list_viewport).w_full().h(list_h);

    let panel = col()
        .key("palette-panel")
        .role("dialog")
        .label("Quick Jump")
        .w(540.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.55 } else { 0.20 }))
        .transition(Transition::scale(0.97).combined(Transition::opacity()))
        .modal(true, |s: &mut State| s.close_palette())
        .child(row().w_full().px(14.0).py(12.0).gap(10.0).center_y().child(input).child(text("⌘K").font(style::META).color(p.text_3)))
        .child(rune::rule(1.0, p.hairline))
        .child(list_area);

    Some(
        col()
            .key("palette-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .pt(top_pad)
            .items_center()
            .fill(p.scrim)
            .transition(Transition::opacity())
            .child(panel),
    )
}

pub fn toasts(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let entries = s.toasts.entries();
    if entries.is_empty() {
        return None;
    }
    let mut toast_kit = k.clone();
    toast_kit.c.layer_01 = p.card;
    toast_kit.elevation.floating = vec![
        rune::Shadow { y: 2.0, blur: 10.0, color: oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.24 } else { 0.06 }), ..rune::Shadow::default() },
        rune::Shadow { spread: 0.5, color: p.hairline, ..rune::Shadow::default() },
    ];
    let mut items = Vec::new();
    for entry in entries.iter().rev().take(3).rev() {
        let tid = entry.id;
        let mut t = Toast::new(format!("toast-{tid}"), entry.options.title.clone());
        if let Some(desc) = &entry.options.description {
            t = t.description(desc.clone());
        }
        match entry.options.kind {
            ToastKind::UndoArchive { project_id, was_archived } => {
                t = t.icon(&toast_kit, toast_kit.glyph.check).action(&toast_kit, "Undo", true, move |s: &mut State, _tx: &mut Tx| {
                    s.dismiss_toast(tid);
                    s.set_archived_inner(project_id, was_archived, false);
                });
            }
            ToastKind::UndoNoteArchive { page_id, was_archived } => {
                t = t.icon(&toast_kit, toast_kit.glyph.check).action(&toast_kit, "Undo", true, move |s: &mut State, _tx: &mut Tx| {
                    s.dismiss_toast(tid);
                    let standing = if was_archived { Standing::Archived } else { Standing::Current };
                    s.set_page_standing(page_id, standing, true);
                });
            }
            ToastKind::UndoDismiss { update_id } => {
                t = t.icon(&toast_kit, toast_kit.glyph.check).action(&toast_kit, "Undo", true, move |s: &mut State, _tx: &mut Tx| {
                    s.dismiss_toast(tid);
                    s.undismiss_attention(update_id);
                });
            }
            ToastKind::Flagged { project_id } => {
                t = t.icon(&toast_kit, toast_kit.glyph.check).action(&toast_kit, "Review", true, move |s: &mut State, tx: &mut Tx| {
                    s.dismiss_toast(tid);
                    s.open_flag_review(project_id, tx);
                });
            }
            ToastKind::Error => {
                t = t.icon(&toast_kit, toast_kit.glyph.circle_x);
            }
            ToastKind::Info => {
                t = t.icon(&toast_kit, toast_kit.glyph.check);
            }
        }
        t = t.on_close(move |s: &mut State| s.dismiss_toast(tid));
        items.push(t.build(&toast_kit).radius(12.0));
    }
    #[cfg(feeder_sparkle)]
    let bottom = if s.updates.is_visible() { 52.0 } else { 16.0 };
    #[cfg(not(feeder_sparkle))]
    let bottom = 16.0;
    Some(
        col()
            .key("toast-region")
            .role("region")
            .label("Notifications")
            .pin(None, None, Some(16.0), Some(bottom))
            .gap(8.0)
            .on_hover_change(|s: &mut State, inside: bool, tx: &mut Tx| {
                let now = s.clock;
                s.toasts.step(if inside { ToastEvent::PointerOver { now } } else { ToastEvent::PointerLeft { now } });
                tx.wake_after(std::time::Duration::from_millis(16));
            })
            .children(items),
    )
}

pub fn delete_confirm(s: &State, p: &Palette, k: &Kit) -> Option<El> {
    let uid = s.nav.delete_confirm?;
    let panel = col()
        .key("delete-confirm")
        .role("dialog")
        .label("Delete update")
        .w(380.0)
        .padding(22.0)
        .gap(14.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.5 } else { 0.18 }))
        .transition(Transition::scale(0.96).combined(Transition::opacity()))
        .modal(true, |s: &mut State| s.nav.delete_confirm = None)
        .child(text("Delete this update?").font(style::HEADING).color(p.text))
        .child(text("This deletes the update and its attached media. You can't undo it.").font(style::META).color(p.text_3).wrap())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(rune::spacer())
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(|s: &mut State| s.nav.delete_confirm = None).build(k))
                .child(Button::new("Delete").variant(ButtonVariant::Danger).on_press(move |s: &mut State| s.delete_update(uid)).build(k)),
        );

    Some(
        el().key("delete-scrim").absolute(0.0, 0.0).w_full().h_full().fill(p.scrim).center().transition(Transition::opacity()).child(panel),
    )
}

pub fn settings(s: &State, p: &Palette, k: &Kit, layer: &mut Vec<El>) {
    if !s.nav.settings_open {
        return;
    }
    let st = s.settings;
    let theme = SegmentedControl::new(&Theme::ALL.map(Theme::label), Some(st.theme.index()))
        .label("Theme")
        .on_pick(|s: &mut State, i: usize, _: &mut Tx| {
            if let Some(theme) = Theme::from_index(i) {
                s.settings.theme = theme;
                s.save_settings();
            }
        })
        .build(k);
    let folders = Switch::new(st.show_folders)
        .label("Show folder names")
        .hide_label()
        .on_toggle(|s: &mut State| {
            s.settings.show_folders = !s.settings.show_folders;
            s.save_settings();
        })
        .build(k);
    let notify = Switch::new(st.notify_updates)
        .label("Notify on new updates")
        .hide_label()
        .on_toggle(|s: &mut State| {
            s.settings.notify_updates = !s.settings.notify_updates;
            s.save_settings();
        })
        .build(k);
    let store = style::home_relative(&feeder_core::data_dir());

    let storage = row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(store).font(style::PATH).color(p.text_2).truncate().selectable(true))
                .child(text("Database, screenshots, and settings").font(style::META).color(p.text_3)),
        )
        .child(
            bar_button("reveal", "Show in Finder", p)
                .border(1.0, p.hairline)
                .on_press(|_: &mut State| reveal_path(&feeder_core::data_dir())),
        );

    let mut pops = Vec::new();
    let page = match s.nav.settings_page {
        SettingsPage::General => col().w_full().gap(28.0).child(curator_settings::header(p, "General", "")).child(curator_settings::group(
            p,
            None,
            vec![
                curator_settings::labeled(p, "Theme", None, theme),
                curator_settings::labeled(p, "New update banners", Some("A macOS notification when an agent posts"), notify),
                curator_settings::labeled(p, "Show folder names", Some("Under renamed projects in Feed"), folders),
            ],
        )),
        SettingsPage::Agents => col()
            .w_full()
            .gap(28.0)
            .child(curator_settings::header(
                p,
                "Connected Tools",
                "Connect adds Feeder to the tool’s settings. Connected tools can read and change your Feed and Library.",
            ))
            .child(agents_section(s, p, k))
            .child(cli_section(s, p, k)),
        SettingsPage::Curator => curator_settings::pane(s, p, k, &mut pops),
        SettingsPage::Storage => col()
            .w_full()
            .gap(28.0)
            .child(curator_settings::header(p, "Storage", "Everything Feeder keeps stays on this Mac."))
            .child(section(p, "Data folder", vec![storage]))
            .child(uninstall_section(s, p, k))
            .child(text(format!("Feeder {}", env!("CARGO_PKG_VERSION"))).font(style::META).color(p.text_3)),
    };

    let mut nav =
        col().key("settings-nav").w(200.0).h_full().gap(2.0).px(12.0).pt(20.0).pb(16.0).fill(p.bg).role("tablist").label("Settings pages");
    nav = nav.child(text("Settings").font(style::HEADING).color(p.text).px(10.0).pb(14.0));
    for page in SettingsPage::ALL {
        let current = s.nav.settings_page == page;
        nav = nav.child(
            row()
                .key(format!("settings-nav-{page:?}"))
                .w_full()
                .px(10.0)
                .h(30.0)
                .center_y()
                .radius(7.0)
                .role("tab")
                .checked(current)
                .label(page.label())
                .focusable(true)
                .focus_ring(2.0, 1.0, k.c.border_focus)
                .fill(if current { p.hover } else { rune::Color::TRANSPARENT })
                .hover(p.hover)
                .on_press(move |s: &mut State| {
                    s.nav.settings_page = page;
                    s.curator.close_select();
                    s.agents.commit_nickname_edit();
                })
                .child(text(page.label()).font(if current { style::NAME } else { style::BODY }).color(if current {
                    p.text
                } else {
                    p.text_2
                })),
        );
    }

    let done = row().w_full().px(20.0).pt(14.0).child(rune::spacer()).child(
        Button::new("Done")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| s.close_settings())
            .build(k)
            .key("settings-done"),
    );

    let viewport = col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(col().w_full().px(36.0).pt(4.0).pb(32.0).child(page).key(format!("settings-page-{:?}", s.nav.settings_page)))
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_edge_fade(12.0);
    let scroll = scroll_bar(k, "settings-scroll-area", "settings-body", viewport).grow(1.0).min_w(0.0).min_h(0.0);

    let content = col().grow(1.0).min_w(0.0).h_full().child(done).child(scroll);

    let panel = row()
        .key("settings")
        .role("dialog")
        .label("Settings")
        .w_full()
        .max_w(840.0)
        .h_full()
        .max_h(640.0)
        .min_w(0.0)
        .min_h(0.0)
        .radius(16.0)
        .fill(p.card)
        .border(1.0, p.hairline)
        .clip_rounded(16.0)
        .shadow(18.0, 60.0, oklch(0.0, 0.0, 0.0).alpha(if p.dark { 0.5 } else { 0.18 }))
        .transition(Transition::scale(0.96).combined(Transition::opacity()))
        .modal(true, |s: &mut State| s.close_settings())
        .child(nav)
        .child(el().w(1.0).h_full().fill(p.hairline))
        .child(content);

    layer.push(
        col()
            .key("settings-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(p.scrim)
            .center()
            .padding(24.0)
            .transition(Transition::opacity())
            .child(panel),
    );
    layer.extend(pops);
}

const AGENTS_SECTION_KEY: &str = "settings-agents";

fn tool_account_label(s: &State, tool: Tool) -> Option<&str> {
    tool.account_backend().and_then(|backend| s.curator_sign_in.account_label(backend))
}

fn tool_context_detail(tool: Tool, has_nickname: bool, account: Option<&str>) -> Option<String> {
    match (has_nickname, account) {
        (true, Some(account)) => Some(format!("{} · {account}", tool.name())),
        (true, None) => Some(tool.name().to_string()),
        (false, Some(account)) => Some(account.to_string()),
        (false, None) => None,
    }
}

pub(crate) fn tool_account_detail(s: &State, tool: Tool) -> Option<String> {
    tool_context_detail(tool, s.agents.has_nickname(tool), tool_account_label(s, tool))
}

fn agents_section(s: &State, p: &Palette, k: &Kit) -> El {
    let note = |t: &str| text(t.to_string()).font(style::META).color(p.text_3).wrap();
    let empty_note = |t: String| text(t).font(style::BODY).color(p.text_3).wrap().px(16.0).py(12.0);
    let mut missing_note = None;
    let tool_rows: Vec<El> = match &s.agents.rows {
        None => vec![empty_note("Looking for tools on this Mac…".into())],
        Some(found) if found.is_empty() => {
            let supported: Vec<&str> = Tool::ALL.into_iter().map(Tool::name).collect();
            vec![empty_note(format!(
                "None of the supported tools ({}) were found. Paste the MCP config below into your tool instead, or click Scan Again after installing one.",
                supported.join(", ")
            ))]
        }
        Some(found) => {
            let missing: Vec<&str> = Tool::ALL.into_iter().filter(|t| !found.iter().any(|(f, _)| f == t)).map(Tool::name).collect();
            if !missing.is_empty() {
                missing_note = Some(format!("Not detected on this Mac: {}.", missing.join(", ")));
            }
            found.iter().map(|(tool, link)| agent_row(s, p, k, *tool, link)).collect()
        }
    };
    let scanning = s.agents.is_scanning();
    let rescan = Button::new(if scanning { "Scanning…" } else { "Scan Again" })
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .disabled(scanning)
        .on_press(|s: &mut State| s.rescan_clis())
        .build(k)
        .key("agents-rescan");
    let copy_label = if s.is_copied(CopyTarget::McpConfig) { "Copied" } else { "Copy Config" };
    let copy_button = Button::new(copy_label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press_tx(|s: &mut State, tx: &mut Tx| {
            tx.copy(setup::mcp_json(&setup::feeder_binary()));
            s.mark_copied(CopyTarget::McpConfig);
        })
        .build(k)
        .key("copy-mcp");
    let another_row = curator_settings::labeled(p, "Another tool", Some("Paste this MCP config into its settings"), copy_button);

    let mut out = col().key(AGENTS_SECTION_KEY).w_full().gap(12.0).child(curator_settings::group_with_action(
        p,
        "Tools on this Mac",
        rescan,
        tool_rows,
    ));
    if let Some(missing) = missing_note {
        out = out.child(note(&missing));
    }
    out.child(curator_settings::group(p, None, vec![another_row]))
        .child(note("Connecting adds Feeder’s MCP server and two skills. Restart a tool after connecting or disconnecting it, then ask an agent in any project to post an update."))
}

fn agent_row(s: &State, p: &Palette, k: &Kit, tool: Tool, link: &Link) -> El {
    let action = |label: &str, variant: ButtonVariant, connect: bool| {
        Button::new(label.to_string())
            .variant(variant)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut State| {
                let wake = s.wake.clone();
                if connect {
                    s.agents.connect(tool, wake.as_ref());
                } else {
                    s.agents.disconnect(tool, wake.as_ref());
                }
            })
            .build(k)
            .key(format!("agent-action-{}", tool.id()))
    };
    let busy = |t: &str| text(t.to_string()).font(style::META).color(p.text_3);
    let control = match link {
        Link::Connected => action("Disconnect", ButtonVariant::GhostMuted, false),
        Link::Missing => action("Connect", ButtonVariant::Outline, true),
        Link::Outdated => action("Update", ButtonVariant::Outline, true),
        Link::Manual => text("Edit by hand".to_string()).font(style::META).color(p.text_3),
        Link::Failed { action: failed_action, .. } => action("Try Again", ButtonVariant::Outline, *failed_action == ToolAction::Connect),
        Link::Connecting => busy("Connecting…"),
        Link::Disconnecting => busy("Disconnecting…"),
    };
    let editing_this = s.agents.editing_tool() == Some(tool);
    let can_rename = !editing_this && matches!(link, Link::Connected | Link::Outdated | Link::Manual);
    let mut trailing = row().gap(6.0).center_y();
    if can_rename {
        trailing = trailing.child(
            Button::new("Rename")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                    s.agents.start_nickname_edit(tool);
                    tx.focus_when_shown(format!("agent-nick-{}", tool.id()), false);
                })
                .build(k)
                .key(format!("agent-rename-{}", tool.id())),
        );
    }
    trailing = trailing.child(control);

    let detail = tool_account_detail(s, tool);
    let with_detail = |base: &str| match &detail {
        Some(d) => format!("{base} · {d}"),
        None => base.to_string(),
    };
    let status = |t: String, color| text(t).font(style::META).color(color).truncate();
    let state = match link {
        Link::Connected => Some(
            row()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(p.live))
                .child(status(with_detail("Connected"), p.text_2)),
        ),
        Link::Outdated => Some(row().min_w(0.0).child(status(with_detail("Set up for another copy of Feeder"), p.text_3))),
        Link::Manual => Some(row().min_w(0.0).child(status(with_detail("Couldn't read the config; fix it by hand"), p.text_3))),
        Link::Failed { reason, .. } => {
            Some(row().min_w(0.0).child(status(format!("Couldn’t change it: {reason}"), k.c.danger.fg).help(reason.clone())))
        }
        Link::Missing | Link::Connecting | Link::Disconnecting => detail.map(|d| row().min_w(0.0).child(status(d, p.text_3))),
    };
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(text(s.agents.display_name(tool)).font(style::NAME).color(p.text).truncate());
    if let Some(state) = state {
        words = words.child(state);
    }
    let header = row()
        .w_full()
        .min_h(28.0)
        .gap(12.0)
        .center_y()
        .child(el().size(20.0, 20.0).center().child(agents::mark(tool.name(), p, 18.0, s.agent_icon(tool.name()))))
        .child(words)
        .child(trailing);

    let mut card = col().key(format!("agent-{}", tool.id())).w_full().gap(10.0).px(16.0).py(12.0).child(header);
    if editing_this {
        let edit = s.agents.nickname_edit(tool).cloned().unwrap_or_else(|| TextEdit::new(""));
        let mut input = TextInput::new(&edit)
            .label(format!("Nickname for {}", tool.name()))
            .placeholder("Personal, Work, account label…")
            .width(None)
            .on_edit(move |s: &mut State| s.agents.nickname_edit_mut(tool))
            .on_change(move |s: &mut State, _| s.agents.on_nickname_change(tool))
            .on_action(move |s: &mut State, _| s.agents.clear_nickname_edit(tool))
            .on_submit(move |s: &mut State, tx: &mut Tx| {
                s.agents.commit_nickname_edit();
                tx.focus_when_shown(format!("agent-rename-{}", tool.id()), false);
            })
            .on_key(move |s: &mut State, e: &KeyEvent, tx: &mut Tx| {
                if matches!(e.key, Key::Escape) {
                    s.agents.cancel_nickname_edit();
                    tx.focus_when_shown(format!("agent-rename-{}", tool.id()), false);
                    return true;
                }
                false
            });
        if !edit.text.is_empty() {
            input = input.clear_button();
        }
        let editor = col()
            .w_full()
            .pl(32.0)
            .gap(6.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(input.build(k).key(format!("agent-nick-{}", tool.id())).grow(1.0).min_w(0.0))
                    .child(
                        Button::new("Done")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Small)
                            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                                s.agents.commit_nickname_edit();
                                tx.focus_when_shown(format!("agent-rename-{}", tool.id()), false);
                            })
                            .build(k)
                            .key(format!("agent-nick-done-{}", tool.id())),
                    ),
            )
            .child(text("Leave blank to show the default tool name.").font(style::META).color(p.text_3));
        card = card.child(editor);
    }
    card
}

fn cli_section(s: &State, p: &Palette, k: &Kit) -> El {
    let install_btn = |label: &str| {
        Button::new(label.to_string())
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| {
                let wake = s.wake.clone();
                s.agents.install_cli(wake.as_ref());
            })
            .build(k)
            .key("cli-install")
    };
    let busy = |t: &str| text(t.to_string()).font(style::META).color(p.text_3);
    let (subtitle, subtitle_color, dot, control): (String, rune::Color, bool, El) = match &s.agents.cli {
        CliStatus::Checking => ("Checking this Mac…".into(), p.text_3, false, busy("Checking…")),
        CliStatus::Installed { path, on_path: true } => {
            (format!("Installed at {}", style::home_relative(path)), p.text_2, true, busy("Installed"))
        }
        CliStatus::Installed { path, on_path: false } => (
            format!("Found at {}, not in your PATH", style::home_relative(path)),
            p.text_3,
            false,
            install_btn("Install Command Line Tool"),
        ),
        CliStatus::NotInstalled => {
            ("Lets scripts and tools run feeder from the terminal".into(), p.text_3, false, install_btn("Install Command Line Tool"))
        }
        CliStatus::Installing => ("Linking feeder into ~/.local/bin…".into(), p.text_3, false, busy("Installing…")),
        CliStatus::Failed(reason) => (format!("Couldn’t install it: {reason}"), k.c.danger.fg, false, install_btn("Try Again")),
    };
    let mut detail = row().gap(6.0).center_y();
    if dot {
        detail = detail.child(el().size(6.0, 6.0).radius(3.0).fill(p.live));
    }
    detail = detail.child(text(subtitle).font(style::META).color(subtitle_color).truncate());
    let cli_row = row()
        .key("settings-cli-row")
        .w_full()
        .min_h(36.0)
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .child(col().grow(1.0).min_w(0.0).gap(2.0).child(text("feeder").font(style::NAME).color(p.text)).child(detail))
        .child(control);
    curator_settings::group(p, Some("Command line tool"), vec![cli_row])
}

fn uninstall_section(s: &State, p: &Palette, k: &Kit) -> El {
    let note = |t: &str| text(t.to_string()).font(style::META).color(p.text_3).wrap();
    let any_connected = s.agents.rows.iter().flatten().any(|(_, l)| matches!(l, Link::Connected | Link::Outdated | Link::Disconnecting));
    let any_failed = s.agents.rows.iter().flatten().any(|(_, l)| matches!(l, Link::Failed { .. }));
    let mut rows = vec![note("This removes Feeder’s connection, its unedited managed skills, and the command line link it installed.")];
    if let CliStatus::Failed(reason) = &s.agents.cli {
        rows.push(note(&format!("Command line tool: {reason}")));
    }
    if s.agents.uninstalled && !any_connected && !any_failed {
        rows.push(note("Feeder is out of your tools. Quit Feeder and move it to the Trash. To delete your projects and library too, delete the data folder above."));
    } else {
        rows.push(
            Button::new("Remove Feeder from All Tools")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| {
                    let wake = s.wake.clone();
                    s.agents.disconnect_all(wake.as_ref());
                })
                .build(k)
                .key("uninstall-tools")
                .self_start(),
        );
    }
    section(p, "Uninstall", rows)
}

fn section(p: &Palette, title: &str, rows: Vec<El>) -> El {
    let head = row().w_full().center_y().gap(8.0).child(text(title.to_string()).font(style::NAME).color(p.text_2));
    let mut c = col().w_full().gap(12.0).child(head);
    for r in rows {
        c = c.child(r);
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go_to_rows(s: &State) -> Vec<(String, String)> {
        palette_items(s).into_iter().filter(|item| item.title.starts_with("Go to ")).map(|item| (item.title, item.subtitle)).collect()
    }

    #[test]
    fn palette_go_rows_match_the_tab_table() {
        let s = State::new();
        let expected = [
            ("Go to Progress", "Weekly updates and standup drafts · ⌘6"),
            ("Go to Feed", "Projects and active updates · ⌘1"),
            ("Go to Tasks", "Planner tasks across your sources · ⌘2"),
            ("Go to Calendar", "This week's schedule in Planner"),
            ("Go to Library", "Lessons learned across projects · ⌘3"),
            ("Go to Skills", "Shared skills across your agent tools · ⌘4"),
            ("Go to Curator", "Ask questions or review flags · ⌘5"),
        ]
        .map(|(title, subtitle)| (title.to_string(), subtitle.to_string()));
        assert_eq!(go_to_rows(&s), expected);
    }

    fn sample_page(id: i64, title: &str, body: &str) -> feeder_core::Page {
        feeder_core::Page {
            id,
            kind: feeder_core::Kind::Note,
            topic: "engineering".into(),
            title: title.into(),
            tags: Vec::new(),
            body: body.into(),
            project_id: None,
            agent: "You".into(),
            created_at: 1_000,
            updated_at: 1_000,
            revision: 1,
            standing: Standing::Current,
            helped: 0,
            human_edited: false,
        }
    }

    #[test]
    fn palette_page_search_computes_once_per_query() {
        let mut s = State::new();
        s.notebook.pages = vec![sample_page(1, "Signing releases", "Use notarytool"), sample_page(2, "Other", "nothing here")];
        let fold = Fold::default();
        assert_eq!(palette_page_ids(&s, "notarytool", &fold), vec![1]);

        *s.search.palette_pages.borrow_mut() = Some(("notarytool".into(), s.notebook.pages.len(), vec![99]));
        assert_eq!(palette_page_ids(&s, "notarytool", &fold), vec![99], "the same query and page count reuse the cached ids");
        assert_eq!(palette_page_ids(&s, "signing", &fold), vec![1], "a new query recomputes");
    }

    #[test]
    fn palette_page_search_matches_titles_bodies_and_skips_archived_notes() {
        let mut s = State::new();
        let mut archived = sample_page(3, "Needle in a haystack", "");
        archived.standing = Standing::Archived;
        s.notebook.pages = vec![
            sample_page(1, "Needle title", ""),
            sample_page(2, "Body", "the needle is here"),
            archived,
            sample_page(4, "Note four", "needle"),
            sample_page(5, "Note five", "needle"),
            sample_page(6, "Note six", "needle"),
        ];
        assert_eq!(palette_page_ids(&s, "needle", &Fold::default()), vec![1, 2, 4, 5], "archived notes are skipped and four is the cap");
    }

    #[test]
    fn tool_context_detail_combines_nickname_tool_name_and_account() {
        assert_eq!(
            tool_context_detail(Tool::ClaudeCode, true, Some("alex@example.com · Team")).as_deref(),
            Some("Claude Code · alex@example.com · Team")
        );
        assert_eq!(tool_context_detail(Tool::Cursor, true, None).as_deref(), Some("Cursor"));
        assert_eq!(tool_context_detail(Tool::Codex, false, Some("alex@example.com · Plus")).as_deref(), Some("alex@example.com · Plus"));
        assert_eq!(tool_context_detail(Tool::Cursor, false, None), None);
    }
}
