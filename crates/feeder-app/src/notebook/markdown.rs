use feeder_core::Fences;
use feeder_core::count_markdown_tasks;
use rune::{Color, El, Icon, Span, Tx, col, el, icon, oklch, row, text};
use rune_kit::syntax::{self, SyntaxTheme};
use rune_kit::{Kit, Markdown};

use crate::style::{self, Palette};
use crate::{State, feed};

const LIVE_WORD_FADE: f32 = 0.22;

static CALLOUT_NOTE_ICON: Icon = Icon {
    name: "nb-callout-note",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.75" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M8 7.5V10.75" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="8" cy="5.35" r="0.75" fill="currentColor"/>"#,
};

static CALLOUT_TIP_ICON: Icon = Icon {
    name: "nb-callout-tip",
    view: 16.0,
    body: r#"<path d="M6.25 11.75H9.75M6.75 13.75H9.25M5.5 9.25C4.55 8.45 4 7.3 4 6A4 4 0 1 1 12 6C12 7.3 11.45 8.45 10.5 9.25C10.05 9.65 9.75 10.2 9.75 10.85V11.25H6.25V10.85C6.25 10.2 5.95 9.65 5.5 9.25Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CALLOUT_WARN_ICON: Icon = Icon {
    name: "nb-callout-warn",
    view: 16.0,
    body: r#"<path d="M8 2.6L13.7 12.6C14 13.1 13.65 13.75 13.05 13.75H2.95C2.35 13.75 2 13.1 2.3 12.6L8 2.6Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M8 6.4V9.3" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="8" cy="11.45" r="0.7" fill="currentColor"/>"#,
};

static CALLOUT_IMPORTANT_ICON: Icon = Icon {
    name: "nb-callout-important",
    view: 16.0,
    body: r#"<path d="M4.5 2.75H11.5C11.9 2.75 12.25 3.1 12.25 3.5V13.4L8 10.85L3.75 13.4V3.5C3.75 3.1 4.1 2.75 4.5 2.75Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/>"#,
};

static CALLOUT_CAUTION_ICON: Icon = Icon {
    name: "nb-callout-caution",
    view: 16.0,
    body: r#"<path d="M5.75 2.5H10.25L13.5 5.75V10.25L10.25 13.5H5.75L2.5 10.25V5.75L5.75 2.5Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round"/><path d="M8 5.5V8.7" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/><circle cx="8" cy="10.85" r="0.7" fill="currentColor"/>"#,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CalloutKind {
    Note,
    Tip,
    Warning,
    Important,
    Caution,
}

impl CalloutKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "note" | "info" => Some(Self::Note),
            "tip" | "hint" | "takeaway" => Some(Self::Tip),
            "warning" | "warn" => Some(Self::Warning),
            "important" => Some(Self::Important),
            "caution" | "danger" | "bug" => Some(Self::Caution),
            _ => None,
        }
    }

    fn default_title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Warning => "Warning",
            Self::Important => "Important",
            Self::Caution => "Caution",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Note => &CALLOUT_NOTE_ICON,
            Self::Tip => &CALLOUT_TIP_ICON,
            Self::Warning => &CALLOUT_WARN_ICON,
            Self::Important => &CALLOUT_IMPORTANT_ICON,
            Self::Caution => &CALLOUT_CAUTION_ICON,
        }
    }

    fn icon_color(self, p: &Palette) -> Color {
        match self {
            Self::Note => p.text_2,
            Self::Tip => {
                if p.dark {
                    oklch(0.73, 0.085, 155.0)
                } else {
                    oklch(0.49, 0.095, 155.0)
                }
            }
            Self::Warning => {
                if p.dark {
                    oklch(0.76, 0.10, 68.0)
                } else {
                    oklch(0.54, 0.11, 64.0)
                }
            }
            Self::Important => {
                if p.dark {
                    oklch(0.74, 0.09, 255.0)
                } else {
                    oklch(0.50, 0.10, 255.0)
                }
            }
            Self::Caution => {
                if p.dark {
                    oklch(0.73, 0.11, 26.0)
                } else {
                    oklch(0.52, 0.12, 26.0)
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ArticleChunk {
    Markdown { text: String, task_offset: usize },
    Callout { kind: CalloutKind, title: String, body: String, task_offset: usize },
}

fn parse_callout_header(line: &str) -> Option<(CalloutKind, String)> {
    let rest = line.trim_start().strip_prefix('>')?.trim_start();
    let after_open = rest.strip_prefix("[!")?;
    let end = after_open.find(']')?;
    let tag = &after_open[..end];
    let kind = CalloutKind::parse(tag)?;
    let custom = after_open[end + 1..].trim();
    let title = if custom.is_empty() { kind.default_title().to_string() } else { custom.to_string() };
    Some((kind, title))
}

pub(super) fn split_article_chunks(src: &str) -> Vec<ArticleChunk> {
    let lines: Vec<&str> = src.lines().collect();
    let mut chunks = Vec::new();
    let mut buf: Vec<&str> = Vec::new();
    let mut fences = Fences::default();
    let mut task_offset = 0usize;
    let mut i = 0;

    let flush_md = |buf: &mut Vec<&str>, chunks: &mut Vec<ArticleChunk>, task_offset: &mut usize| {
        while buf.first().is_some_and(|l| l.trim().is_empty()) {
            buf.remove(0);
        }
        while buf.last().is_some_and(|l| l.trim().is_empty()) {
            buf.pop();
        }
        if buf.is_empty() {
            return;
        }
        let text = buf.join("\n");
        buf.clear();
        let n = count_markdown_tasks(&text);
        chunks.push(ArticleChunk::Markdown { text, task_offset: *task_offset });
        *task_offset += n;
    };

    while i < lines.len() {
        let line = lines[i];
        if !fences.step(line)
            && let Some((kind, title)) = parse_callout_header(line)
        {
            flush_md(&mut buf, &mut chunks, &mut task_offset);
            let mut body_lines = Vec::new();
            i += 1;
            while i < lines.len() {
                if let Some(after) = lines[i].trim_start().strip_prefix('>') {
                    body_lines.push(after.strip_prefix(' ').unwrap_or(after));
                    i += 1;
                } else {
                    break;
                }
            }
            let body = body_lines.join("\n").trim().to_string();
            let n = count_markdown_tasks(&body);
            chunks.push(ArticleChunk::Callout { kind, title, body, task_offset });
            task_offset += n;
            continue;
        }
        buf.push(line);
        i += 1;
    }
    flush_md(&mut buf, &mut chunks, &mut task_offset);
    chunks
}

fn handle_markdown_link(s: &mut State, url: &str, tx: &mut Tx) {
    if !s.open_feeder_url(url) {
        let _ = tx.open_url(url);
    }
}

pub(crate) fn render_live_markdown(src: &str, reduced_motion: bool, p: &Palette, k: &Kit) -> El {
    let md_style = feed::markdown_style(p, k).body_font(style::PROSE);
    Markdown::new(src.to_string())
        .selectable(true)
        .streaming(true)
        .reveal(if reduced_motion { 0.0 } else { LIVE_WORD_FADE })
        .tasks_read_only()
        .on_link_tx(handle_markdown_link)
        .render(&md_style)
}

pub(crate) fn render_article_markdown(src: &str, page_id: Option<i64>, p: &Palette, k: &Kit) -> El {
    let md_style = feed::markdown_style(p, k).body_font(style::PROSE);
    let article_markdown = |text: String| Markdown::new(text).selectable(true).on_link_tx(handle_markdown_link);
    let chunks = split_article_chunks(src);
    if chunks.is_empty() {
        return el().w_full();
    }
    let mut stack = col().w_full().gap(14.0);
    for (idx, chunk) in chunks.into_iter().enumerate() {
        match chunk {
            ArticleChunk::Markdown { text, task_offset } => {
                let mut md = article_markdown(text);
                if let Some(pid) = page_id {
                    md = md.on_task(move |s: &mut State, _key, local_idx, checked| {
                        s.notebook_toggle_task(pid, task_offset + local_idx, checked);
                    });
                } else {
                    md = md.tasks_read_only();
                }
                stack = stack.child(md.render(&md_style).key(format!("nb-md-{idx}")));
            }
            ArticleChunk::Callout { kind, title, body, task_offset } => {
                let glyph = el().pt(2.0).child(icon(kind.icon(), 15.0).color(kind.icon_color(p)));
                let mut inner = col().grow(1.0).min_w(0.0).gap(4.0).child(text(title).font(style::NAME).color(p.text));
                if !body.is_empty() {
                    let mut md = article_markdown(body);
                    if let Some(pid) = page_id {
                        md = md.on_task(move |s: &mut State, _key, local_idx, checked| {
                            s.notebook_toggle_task(pid, task_offset + local_idx, checked);
                        });
                    } else {
                        md = md.tasks_read_only();
                    }
                    inner = inner.child(md.render(&md_style));
                }
                stack = stack.child(
                    row()
                        .key(format!("nb-callout-{idx}"))
                        .w_full()
                        .px(14.0)
                        .py(12.0)
                        .gap(10.0)
                        .radius(10.0)
                        .fill(k.c.layer_01)
                        .border(1.0, k.c.border_muted)
                        .items_start()
                        .child(glyph)
                        .child(inner),
                );
            }
        }
    }
    stack
}

pub(super) fn markdown_decorations(src: &str, p: &Palette, k: &Kit) -> Vec<Span> {
    let mut spans = Vec::new();
    let syntax_theme = SyntaxTheme::from_kit(k);
    let syntax_dim = p.text_3.alpha(0.75);
    let code_bg = k.c.layer_02;

    let mut offset = 0usize;
    let mut in_fence = false;
    let mut fence_lang: Option<String> = None;
    let mut fence_body_start = 0usize;

    for raw_line in src.split_inclusive('\n') {
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let line_start = offset;
        let line_end = line_start + line.len();
        offset += raw_line.len();

        let trimmed = line.trim_start();
        if let Some(after_ticks) = trimmed.strip_prefix("```") {
            if line_start < line_end {
                spans.push(Span::new(line_start, line_end).mono().color(syntax_dim));
            }
            if !in_fence {
                in_fence = true;
                let lang = after_ticks.split_whitespace().next().unwrap_or("");
                fence_lang = (!lang.is_empty()).then(|| lang.to_string());
                fence_body_start = offset;
            } else {
                if fence_body_start < line_start {
                    let code_slice = &src[fence_body_start..line_start];
                    spans.push(Span::new(fence_body_start, line_start).mono().size(style::CONTROL.size));
                    let hl = syntax::highlight(fence_lang.as_deref(), code_slice);
                    spans.extend(syntax_theme.spans(&hl, fence_body_start));
                }
                in_fence = false;
                fence_lang = None;
            }
            continue;
        }

        if in_fence {
            continue;
        }

        if line.is_empty() {
            continue;
        }

        if matches!(trimmed, "---" | "***" | "___") {
            spans.push(Span::new(line_start, line_end).color(syntax_dim));
            continue;
        }

        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=4).contains(&hashes) && line[hashes..].starts_with(' ') {
            let size = match hashes {
                1 => style::DISPLAY.size,
                2 => style::TITLE.size,
                _ => style::BODY.size,
            };
            spans.push(Span::new(line_start, line_start + hashes + 1).size(size).color(syntax_dim));
            if line_start + hashes + 1 < line_end {
                spans.push(Span::new(line_start + hashes + 1, line_end).size(size).weight(style::MEDIUM).color(p.text));
            }
            continue;
        }

        if parse_callout_header(line).is_some() {
            let tag_end = line.find(']').map_or(line_end, |idx| line_start + idx + 1);
            spans.push(Span::new(line_start, tag_end).mono().color(syntax_dim));
            if tag_end < line_end {
                spans.push(Span::new(tag_end, line_end).weight(style::MEDIUM).color(p.text));
            }
            continue;
        }

        let indent = line.len() - trimmed.len();
        let mut content_offset = line_start + indent;
        if let Some(after_q) = trimmed.strip_prefix('>') {
            let marker_end = content_offset + 1 + usize::from(after_q.starts_with(' '));
            spans.push(Span::new(content_offset, marker_end).color(syntax_dim));
            if marker_end < line_end {
                spans.push(Span::new(marker_end, line_end).color(p.text_2));
                decorate_inline(&src[marker_end..line_end], marker_end, p, syntax_dim, code_bg, &mut spans);
            }
            continue;
        }

        if trimmed.starts_with("- [ ] ") || trimmed.starts_with("- [x] ") || trimmed.starts_with("- [X] ") {
            let done = trimmed.as_bytes()[3] != b' ';
            let marker_end = content_offset + 6;
            spans.push(Span::new(content_offset, marker_end).mono().color(if done { CalloutKind::Tip.icon_color(p) } else { syntax_dim }));
            if done && marker_end < line_end {
                spans.push(Span::new(marker_end, line_end).color(p.text_3));
            }
            content_offset = marker_end;
        } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
            let marker_end = content_offset + 2;
            spans.push(Span::new(content_offset, marker_end).color(syntax_dim));
            content_offset = marker_end;
        } else if let Some((plen, _)) = parse_ordered_prefix(trimmed) {
            let marker_end = content_offset + plen;
            spans.push(Span::new(content_offset, marker_end).color(syntax_dim));
            content_offset = marker_end;
        }

        if content_offset < line_end {
            decorate_inline(&src[content_offset..line_end], content_offset, p, syntax_dim, code_bg, &mut spans);
        }
    }

    if in_fence && fence_body_start < src.len() {
        let code_slice = &src[fence_body_start..];
        spans.push(Span::new(fence_body_start, src.len()).mono().size(style::CONTROL.size));
        let hl = syntax::highlight(fence_lang.as_deref(), code_slice);
        spans.extend(syntax_theme.spans(&hl, fence_body_start));
    }

    spans
}

fn decorate_inline(text: &str, base: usize, p: &Palette, dim: Color, code_bg: Color, out: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'`'
            && let Some(rel) = text[i + 1..].find('`')
            && rel > 0
        {
            let close = i + 1 + rel;
            out.push(Span::new(base + i, base + i + 1).mono().color(dim));
            out.push(Span::new(base + i + 1, base + close).mono().size(style::CONTROL.size).bg(code_bg, 2.5));
            out.push(Span::new(base + close, base + close + 1).mono().color(dim));
            i = close + 1;
            continue;
        }

        if i + 3 < len
            && bytes[i] == b'*'
            && bytes[i + 1] == b'*'
            && let Some(rel) = text[i + 2..].find("**")
            && rel > 0
        {
            let close = i + 2 + rel;
            out.push(Span::new(base + i, base + i + 2).color(dim));
            out.push(Span::new(base + i + 2, base + close).bold());
            out.push(Span::new(base + close, base + close + 2).color(dim));
            i = close + 2;
            continue;
        }

        if i + 2 < len
            && bytes[i] == b'*'
            && bytes[i + 1] != b'*'
            && bytes[i + 1] != b' '
            && let Some(rel) = text[i + 1..].find('*')
            && rel > 0
        {
            let close = i + 1 + rel;
            out.push(Span::new(base + i, base + i + 1).color(dim));
            out.push(Span::new(base + i + 1, base + close).italic());
            out.push(Span::new(base + close, base + close + 1).color(dim));
            i = close + 1;
            continue;
        }

        if bytes[i] == b'['
            && let Some(mid_rel) = text[i + 1..].find("](")
            && let Some(end_rel) = text[i + 1 + mid_rel + 2..].find(')')
        {
            let mid = i + 1 + mid_rel;
            let end = mid + 2 + end_rel;
            out.push(Span::new(base + i, base + i + 1).color(dim));
            if i + 1 < mid {
                out.push(Span::new(base + i + 1, base + mid).color(p.text).underline(p.text_3));
            }
            out.push(Span::new(base + mid, base + end + 1).color(dim));
            i = end + 1;
            continue;
        }

        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
}

pub(super) fn parse_ordered_prefix(rest: &str) -> Option<(usize, usize)> {
    let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || !rest[digits_len..].starts_with(". ") {
        return None;
    }
    let n: usize = rest[..digits_len].parse().ok()?;
    Some((digits_len + 2, n + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task_offsets(chunks: &[ArticleChunk]) -> Vec<usize> {
        chunks
            .iter()
            .map(|chunk| match chunk {
                ArticleChunk::Markdown { task_offset, .. } | ArticleChunk::Callout { task_offset, .. } => *task_offset,
            })
            .collect()
    }

    #[test]
    fn chunks_number_checkboxes_the_way_the_store_toggles_them() {
        let body = "```\ncode\n``` end\n- [ ] a\n```\n- [ ] b\n";
        assert_eq!(count_markdown_tasks(body), 1);
        assert_eq!(task_offsets(&split_article_chunks(body)), [0]);
        let toggled = feeder_core::toggle_markdown_task(body, 0, true).expect("the first checkbox toggles");
        assert!(toggled.contains("- [x] b"));
        assert!(toggled.contains("- [ ] a"));
    }

    #[test]
    fn a_callout_inside_an_unclosed_fence_stays_fenced() {
        let body = "```\n``` end\n> [!note]\n> - [ ] powered\n\n- [ ] real\n";
        let chunks = split_article_chunks(body);
        assert_eq!(chunks.len(), 1);
        assert_eq!(task_offsets(&chunks), [0]);
        assert_eq!(count_markdown_tasks(body), 0);
    }
}
