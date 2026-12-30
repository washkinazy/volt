use anyhow::{Context, Result};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::{
    Indicator,
    config::{Appearance, Theme},
};

pub const WIDTH: u32 = 304;
pub const HEIGHT: u32 = 84;
const COMPACT_HEIGHT: u32 = 54;
const TRACK_HEIGHT: f32 = 4.0;
const LABEL_SIZE: f32 = 11.25;
const STATUS_SIZE: f32 = 16.5;
const LINE_SPACING: f32 = 3.0;
const ICON_SIZE: f32 = 24.0;
const ICON_GAP: f32 = 10.0;

pub fn height(indicator: Indicator) -> u32 {
    match Content::from(indicator) {
        Content::Level { label: Some(_), .. } => HEIGHT,
        _ => COMPACT_HEIGHT,
    }
}

enum TextOrigin {
    Left { x: f32, y: f32 },
    WithIcon { y: f32 },
}

pub struct Panel {
    fonts: FontSystem,
    glyphs: SwashCache,
    theme: Theme,
    family: Option<String>,
}

impl Panel {
    pub fn new(appearance: Appearance) -> Self {
        let fonts = FontSystem::new();
        let family = appearance.font.as_ref().and_then(|name| {
            fonts
                .db()
                .faces()
                .flat_map(|face| &face.families)
                .find(|(family, _)| family.eq_ignore_ascii_case(name))
                .map(|(family, _)| family.clone())
        });
        Self {
            fonts,
            glyphs: SwashCache::new(),
            theme: appearance.theme,
            family,
        }
    }

    pub fn draw(
        &mut self,
        width: u32,
        height: u32,
        scale: u32,
        indicator: Indicator,
    ) -> Result<Pixmap> {
        let mut canvas =
            Pixmap::new(width * scale, height * scale).context("allocate Volt panel")?;
        let factor = scale as f32;
        let width = width as f32;
        let height = height as f32;
        let colors = self.theme.colors;
        let muted = colors.muted_text.0;
        let radius = self.theme.panel.corner_radius;
        let transform = Transform::from_scale(factor, factor);

        rounded(
            &mut canvas,
            [0.0, 0.0, width, height],
            radius,
            colors.border.0,
            transform,
        );
        rounded(
            &mut canvas,
            [1.0, 1.0, width - 2.0, height - 2.0],
            (radius - 1.0).max(0.0),
            colors.card.0,
            transform,
        );
        match Content::from(indicator) {
            Content::Level { label, level } => {
                let (track_x, track_y) = if let Some(label) = label {
                    let label_y = 24.0 - (LABEL_SIZE + LINE_SPACING) / 2.0;
                    self.text(
                        &mut canvas,
                        label,
                        TextOrigin::Left {
                            x: 20.0,
                            y: label_y,
                        },
                        LABEL_SIZE,
                        factor,
                        muted,
                    );
                    (114.0, 49.0)
                } else {
                    (90.0, (height - TRACK_HEIGHT) / 2.0)
                };
                let status_y = track_y + (TRACK_HEIGHT - STATUS_SIZE - LINE_SPACING) / 2.0;
                self.text(
                    &mut canvas,
                    &format!("{level}%"),
                    TextOrigin::Left {
                        x: 20.0,
                        y: status_y,
                    },
                    STATUS_SIZE,
                    factor,
                    colors.text.0,
                );
                let track = (width - track_x - 20.0).max(0.0);
                rounded(
                    &mut canvas,
                    [track_x, track_y, track, TRACK_HEIGHT],
                    TRACK_HEIGHT / 2.0,
                    colors.track.0,
                    transform,
                );
                if level > 0 {
                    rounded(
                        &mut canvas,
                        [
                            track_x,
                            track_y,
                            track * f32::from(level) / 100.0,
                            TRACK_HEIGHT,
                        ],
                        TRACK_HEIGHT / 2.0,
                        colors.accent.0,
                        transform,
                    );
                }
            }
            Content::Status { text, icon, active } => {
                let x = self.text(
                    &mut canvas,
                    text,
                    TextOrigin::WithIcon {
                        y: (height - STATUS_SIZE - LINE_SPACING) / 2.0,
                    },
                    STATUS_SIZE,
                    factor,
                    if active { colors.text.0 } else { muted },
                ) - ICON_SIZE
                    - ICON_GAP;
                let y = (height - ICON_SIZE) / 2.0;
                icon.draw(
                    &mut canvas,
                    Transform::from_row(factor, 0.0, 0.0, factor, x * factor, y * factor),
                    if active { colors.accent.0 } else { muted },
                    colors.card.0,
                );
            }
        }
        Ok(canvas)
    }

    fn text(
        &mut self,
        canvas: &mut Pixmap,
        value: &str,
        origin: TextOrigin,
        size: f32,
        scale: f32,
        color: [u8; 4],
    ) -> f32 {
        let mut buffer = Buffer::new(
            &mut self.fonts,
            Metrics::new(size * scale, (size + LINE_SPACING) * scale),
        );
        buffer.set_text(
            value,
            &Attrs::new()
                .family(
                    self.family
                        .as_deref()
                        .map_or(Family::SansSerif, Family::Name),
                )
                .weight(Weight::SEMIBOLD),
            Shaping::Advanced,
            None,
        );
        let width = canvas.width() as i32;
        let height = canvas.height() as i32;
        let (x, y) = match origin {
            TextOrigin::Left { x, y } => (x, y),
            TextOrigin::WithIcon { y } => {
                buffer.shape_until_scroll(&mut self.fonts, false);
                let text_width = buffer.layout_runs().next().map_or(0.0, |run| run.line_w) / scale;
                let icon_row = ICON_SIZE + ICON_GAP;
                let left = ((width as f32 / scale - text_width - icon_row) / 2.0).max(8.0);
                (left + icon_row, y)
            }
        };
        let start_x = (x * scale).round() as i32;
        let start_y = (y * scale) as i32;
        let pixels = canvas.data_mut();
        buffer.draw(
            &mut self.fonts,
            &mut self.glyphs,
            Color::rgba(color[0], color[1], color[2], color[3]),
            |x, y, _, _, ink| {
                let x = start_x + x;
                let y = start_y + y;
                if (0..width).contains(&x) && (0..height).contains(&y) {
                    // Text is drawn inside the opaque panel.
                    let offset = ((y * width + x) * 4) as usize;
                    let alpha = u16::from(ink.a());
                    for (channel, source) in
                        pixels[offset..offset + 3]
                            .iter_mut()
                            .zip([ink.r(), ink.g(), ink.b()])
                    {
                        *channel = ((u16::from(source) * alpha
                            + u16::from(*channel) * (255 - alpha))
                            / 255) as u8;
                    }
                }
            },
        );
        start_x as f32 / scale
    }
}

enum Content {
    Level {
        label: Option<&'static str>,
        level: u8,
    },
    Status {
        text: &'static str,
        icon: StatusIcon,
        active: bool,
    },
}

impl From<Indicator> for Content {
    fn from(indicator: Indicator) -> Self {
        let level = |label, level| Self::Level { label, level };
        let status = |text, icon, active| Self::Status { text, icon, active };
        let keyboard = |on, enabled, disabled| {
            status(
                if on { enabled } else { disabled },
                StatusIcon::Keyboard,
                on,
            )
        };

        match indicator {
            Indicator::Volume(value) => level(None, value),
            Indicator::Brightness(value) => level(Some("Brightness"), value),
            Indicator::KeyboardBrightness(value) => level(Some("Keyboard backlight"), value),
            Indicator::Muted => status("Volume Muted", StatusIcon::MutedSpeaker, false),
            Indicator::Microphone(true) => {
                status("Microphone On", StatusIcon::Microphone(false), true)
            }
            Indicator::Microphone(false) => {
                status("Microphone Muted", StatusIcon::Microphone(true), false)
            }
            Indicator::CapsLock(on) => keyboard(on, "Caps Lock On", "Caps Lock Off"),
            Indicator::NumLock(on) => keyboard(on, "Num Lock On", "Num Lock Off"),
            Indicator::ScrollLock(on) => keyboard(on, "Scroll Lock On", "Scroll Lock Off"),
        }
    }
}

enum StatusIcon {
    Keyboard,
    MutedSpeaker,
    Microphone(bool),
}

impl StatusIcon {
    fn draw(self, canvas: &mut Pixmap, transform: Transform, color: [u8; 4], card: [u8; 4]) {
        match self {
            Self::Keyboard => {
                rounded(canvas, [1.0, 5.0, 22.0, 14.0], 2.5, color, transform);
                for y in [8.0, 11.0] {
                    for x in [4.0, 8.5, 13.0, 17.5] {
                        rounded(canvas, [x, y, 2.5, 2.0], 0.4, card, transform);
                    }
                }
                rounded(canvas, [6.0, 14.0, 12.0, 2.0], 0.4, card, transform);
            }
            Self::MutedSpeaker => {
                let mut speaker = PathBuilder::new();
                speaker.move_to(4.0, 9.0);
                speaker.line_to(8.0, 9.0);
                speaker.line_to(14.0, 4.0);
                speaker.line_to(14.0, 20.0);
                speaker.line_to(8.0, 15.0);
                speaker.line_to(4.0, 15.0);
                speaker.close();
                if let Some(path) = speaker.finish() {
                    stroke(canvas, &path, 1.8, color, transform);
                }
                muted_slash(canvas, color, card, transform);
            }
            Self::Microphone(muted) => {
                rounded(canvas, [9.0, 2.0, 6.0, 12.0], 3.0, color, transform);
                let mut stand = PathBuilder::new();
                stand.move_to(6.0, 10.5);
                stand.line_to(6.0, 12.0);
                stand.cubic_to(6.0, 20.0, 18.0, 20.0, 18.0, 12.0);
                stand.line_to(18.0, 10.5);
                stand.move_to(12.0, 18.0);
                stand.line_to(12.0, 22.0);
                stand.move_to(9.0, 22.0);
                stand.line_to(15.0, 22.0);
                if let Some(path) = stand.finish() {
                    stroke(canvas, &path, 1.8, color, transform);
                }
                if muted {
                    muted_slash(canvas, color, card, transform);
                }
            }
        }
    }
}

fn muted_slash(canvas: &mut Pixmap, color: [u8; 4], card: [u8; 4], transform: Transform) {
    let mut line = PathBuilder::new();
    line.move_to(4.0, 3.0);
    line.line_to(20.0, 21.0);
    if let Some(path) = line.finish() {
        stroke(canvas, &path, 4.0, card, transform);
        stroke(canvas, &path, 1.8, color, transform);
    }
}

fn stroke(canvas: &mut Pixmap, path: &Path, width: f32, color: [u8; 4], transform: Transform) {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    let style = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    canvas.stroke_path(path, &paint, &style, transform, None);
}

fn rounded(canvas: &mut Pixmap, area: [f32; 4], radius: f32, color: [u8; 4], transform: Transform) {
    let [x, y, width, height] = area;
    let right = x + width;
    let bottom = y + height;
    let r = radius.min(width / 2.0).min(height / 2.0);
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(right - r, y);
    path.quad_to(right, y, right, y + r);
    path.line_to(right, bottom - r);
    path.quad_to(right, bottom, right - r, bottom);
    path.line_to(x + r, bottom);
    path.quad_to(x, bottom, x, bottom - r);
    path.line_to(x, y + r);
    path.quad_to(x, y, x + r, y);
    path.close();
    if let Some(path) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
        canvas.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
}
