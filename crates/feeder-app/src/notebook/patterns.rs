use feeder_core::CANONICAL_TOPICS;
use rune::{Color, El, LineCap, Shape, canvas, el, memo, oklch};

use super::{BANNER_H, DOC_MAX_W, TILE};

#[derive(Clone, Copy)]
pub(super) struct CategoryDuotone {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) hue: f32,
    pub(super) ground: Color,
    bright: Color,
    dim: Color,
    border: Color,
}

pub(super) fn category_duotone(seed: u64, rank: usize, dark: bool) -> CategoryDuotone {
    const GOLDEN_ANGLE: f32 = 137.507_77;
    let jitter = ((seed >> 8) % 100) as f32 / 100.0 * 10.0 - 5.0;
    let hue = (255.0 + rank as f32 * GOLDEN_ANGLE + jitter).rem_euclid(360.0);
    let ground = if dark { oklch(0.21, 0.060, hue) } else { oklch(0.25, 0.068, hue) };
    let bright = if dark { oklch(0.86, 0.095, hue) } else { oklch(0.88, 0.095, hue) };
    let dim = if dark { oklch(0.54, 0.095, hue) } else { oklch(0.56, 0.095, hue) };
    let border = if dark { oklch(0.82, 0.06, hue).alpha(0.16) } else { Color::TRANSPARENT };
    CategoryDuotone { hue, ground, bright, dim, border }
}

fn topic_seed(topic: &str) -> u64 {
    topic.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

pub(super) fn topic_slot(topic: &str) -> usize {
    CANONICAL_TOPICS.iter().position(|t| t.slug == topic).unwrap_or_else(|| CANONICAL_TOPICS.len() + (topic_seed(topic) % 12) as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum PatternKind {
    Fade,
    Bands,
    Rings,
    Wave,
    Checker,
    Scatter,
}

impl PatternKind {
    const ALL: [Self; 6] = [Self::Fade, Self::Bands, Self::Rings, Self::Wave, Self::Checker, Self::Scatter];

    pub(super) fn for_topic(topic: &str, rank: usize) -> Self {
        match topic {
            "nextjs" | "data" => Self::Rings,
            "react-native" | "tooling" | "general" => Self::Bands,
            "react" | "agents" => Self::Wave,
            "rust" => Self::Checker,
            "swift" | "taste" => Self::Scatter,
            "typescript" | "design" => Self::Fade,
            _ => Self::ALL[rank % Self::ALL.len()],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PatternSurface {
    Tile,
    Banner,
}

impl PatternSurface {
    pub(super) const fn size(self) -> [f32; 2] {
        match self {
            Self::Tile => [TILE, TILE],
            Self::Banner => [DOC_MAX_W, BANNER_H],
        }
    }

    pub(super) const fn pad(self) -> f32 {
        match self {
            Self::Tile => 0.0,
            Self::Banner => 7.0,
        }
    }

    const fn key_tag(self) -> &'static str {
        match self {
            Self::Tile => "tile",
            Self::Banner => "banner",
        }
    }
}

const PATTERN_PITCH: f32 = 6.0;
const PATTERN_DOT: f32 = 2.0;

pub(super) fn pattern_grid_dims([w, h]: [f32; 2], pad: f32) -> (usize, usize) {
    let inner_w = (w - pad * 2.0).max(PATTERN_DOT);
    let inner_h = (h - pad * 2.0).max(PATTERN_DOT);
    let nx = (inner_w / PATTERN_PITCH).floor().max(2.0) as usize;
    let ny = (inner_h / PATTERN_PITCH).floor().max(2.0) as usize;
    (nx, ny)
}

fn pattern_dots(seed: u64, kind: PatternKind, palette: CategoryDuotone, [w, h]: [f32; 2], pad: f32) -> Shape {
    let mut rng = seed | 1;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f32 / (1u64 << 53) as f32
    };
    let (freq, phase, angle, cx, cy) = (2.0 + next() * 4.0, next() * std::f32::consts::TAU, next() * std::f32::consts::PI, next(), next());
    let flip = next() < 0.5;
    let (nx, ny) = pattern_grid_dims([w, h], pad);
    let inset_x = (w - (nx as f32 - 1.0) * PATTERN_PITCH) / 2.0;
    let inset_y = (h - (ny as f32 - 1.0) * PATTERN_PITCH) / 2.0;
    let aspect = (nx - 1) as f32 / (ny - 1) as f32;
    let cx = cx * aspect;
    let dir = (seed >> 3) % 4;
    let mut shape = Shape::new();
    for row_i in 0..ny {
        for col_i in 0..nx {
            let u = col_i as f32 / (ny - 1) as f32;
            let across = col_i as f32 / (nx - 1) as f32;
            let mut v = row_i as f32 / (ny - 1) as f32;
            if flip {
                v = 1.0 - v;
            }
            let r = next();
            let on = match kind {
                PatternKind::Fade => {
                    let t = match dir {
                        0 => v,
                        1 => 1.0 - v,
                        2 => across,
                        _ => (across + v) / 2.0,
                    };
                    r < t.powf(1.3)
                }
                PatternKind::Bands => ((u * angle.cos() + v * angle.sin()) * freq + phase).rem_euclid(1.0) < 0.45,
                PatternKind::Rings => (((u - cx).hypot(v - cy)) * freq * 1.5).rem_euclid(1.0) < 0.5,
                PatternKind::Wave => v > 0.5 + 0.28 * (u * freq * 1.2 + phase).sin() - r * 0.08,
                PatternKind::Checker => (((u * freq * 1.5) as i32 + (v * freq * 1.5) as i32) % 2 == 0) && r < 0.9,
                PatternKind::Scatter => r < 0.36,
            };
            if !on {
                continue;
            }
            let tone = if next() < 0.55 { palette.bright } else { palette.dim };
            let centre = [inset_x + col_i as f32 * PATTERN_PITCH, inset_y + row_i as f32 * PATTERN_PITCH];
            shape = shape.line(centre, centre, PATTERN_DOT, LineCap::Round, tone);
        }
    }
    shape
}

fn pattern_field(topic: &str, rank: usize, dark: bool, surface: PatternSurface) -> El {
    let seed = topic_seed(topic);
    let [w, h] = surface.size();
    memo(format!("nb-pattern-{}-{topic}", surface.key_tag()), (seed, rank, dark), || {
        let kind = PatternKind::for_topic(topic, rank);
        let palette = category_duotone(seed, rank, dark);
        el().size(w, h)
            .fill(palette.ground)
            .child(canvas(pattern_dots(seed, kind, palette, [w, h], surface.pad())).size(w, h).absolute(0.0, 0.0))
            .a11y_hidden()
    })
}

pub(super) fn pattern_tile(topic: &str, rank: usize, dark: bool) -> El {
    let palette = category_duotone(topic_seed(topic), rank, dark);
    el().size(TILE, TILE)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(palette.ground)
        .border(1.0, palette.border)
        .child(pattern_field(topic, rank, dark, PatternSurface::Tile))
        .a11y_hidden()
}

pub(super) fn pattern_banner(topic: &str, rank: usize, dark: bool) -> El {
    let palette = category_duotone(topic_seed(topic), rank, dark);
    el().key("nb-banner")
        .w_full()
        .h(BANNER_H)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(palette.ground)
        .border(1.0, palette.border)
        .child(pattern_field(topic, rank, dark, PatternSurface::Banner))
        .a11y_hidden()
}
