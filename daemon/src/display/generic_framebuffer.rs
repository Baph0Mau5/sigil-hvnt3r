use async_trait::async_trait;
use image::{AnimationDecoder, DynamicImage, codecs::gif::GifDecoder, imageops::FilterType};
use std::io::Cursor;
use std::time::{Duration, Instant};

use crate::config::{self, UiLevel};
use crate::display::DisplayState;
use crate::display::font;
use rayhunter::analysis::analyzer::EventType;

use log::{error, info};
use tokio::sync::mpsc::Receiver;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use include_dir::{Dir, include_dir};

const REFRESH_RATE: u64 = 1000; //how often in milliseconds to refresh the display

#[derive(Copy, Clone)]
pub struct Dimensions {
    pub height: u32,
    pub width: u32,
}

#[derive(Copy, Clone)]
pub enum LinePattern {
    Solid,
    Dashed, // _ _ _ _
    Dotted, // . . . .
}

#[allow(dead_code)]
#[derive(Copy, Clone)]
pub enum Color {
    Red,
    Green,
    Blue,
    White,
    Black,
    Cyan,
    Yellow,
    Pink,
    Orange,
}

impl Color {
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Color::Red => (0xff, 0, 0),
            Color::Green => (0, 0xff, 0),
            Color::Blue => (0, 0, 0xff),
            Color::White => (0xff, 0xff, 0xff),
            Color::Black => (0, 0, 0),
            Color::Cyan => (0, 0xff, 0xff),
            Color::Yellow => (0xff, 0xff, 0),
            Color::Pink => (0xfe, 0x24, 0xff),
            Color::Orange => (0xff, 0xa5, 0),
        }
    }
}

fn display_style_from_state(state: DisplayState, colorblind_mode: bool) -> (Color, LinePattern) {
    match state {
        DisplayState::Paused => (Color::White, LinePattern::Solid),
        DisplayState::Recording => {
            if colorblind_mode {
                (Color::Blue, LinePattern::Solid)
            } else {
                (Color::Green, LinePattern::Solid)
            }
        }
        DisplayState::WarningDetected { event_type } => match event_type {
            EventType::Informational => {
                if colorblind_mode {
                    (Color::Blue, LinePattern::Solid)
                } else {
                    (Color::Green, LinePattern::Solid)
                }
            }
            EventType::Low => (Color::Yellow, LinePattern::Dotted),
            EventType::Medium => (Color::Orange, LinePattern::Dashed),
            EventType::High => (Color::Red, LinePattern::Solid),
        },
    }
}

#[async_trait]
pub trait GenericFramebuffer: Send + 'static {
    fn dimensions(&self) -> Dimensions;

    async fn write_buffer(&mut self, buffer: Vec<(u8, u8, u8)>); // rgb, row-wise, left-to-right, top-to-bottom

    async fn write_dynamic_image(&mut self, img: DynamicImage) {
        let dimensions = self.dimensions();
        let mut width = img.width();
        let mut height = img.height();
        let resized_img: DynamicImage;
        if height > dimensions.height || width > dimensions.width {
            resized_img = img.resize(dimensions.width, dimensions.height, FilterType::CatmullRom);
            width = dimensions.width.min(resized_img.width());
            height = dimensions.height.min(resized_img.height());
        } else {
            resized_img = img;
        }
        let img_rgba8 = resized_img.as_rgba8().unwrap();
        let mut buf = Vec::with_capacity((height * width).try_into().unwrap());
        for y in 0..height {
            for x in 0..width {
                let px = img_rgba8.get_pixel(x, y);
                buf.push((px[0], px[1], px[2]));
            }
        }

        self.write_buffer(buf).await
    }

    async fn draw_gif(&mut self, img_buffer: &[u8]) {
        let cursor = Cursor::new(img_buffer);
        if let Ok(decoder) = GifDecoder::new(cursor) {
            let frames: Vec<_> = decoder
                .into_frames()
                .filter_map(|f| f.ok())
                .map(|frame| {
                    let (numerator, _) = frame.delay().numer_denom_ms();
                    let img = DynamicImage::from(frame.into_buffer());
                    (img, numerator as u64)
                })
                .collect();

            for (img, delay_ms) in frames {
                self.write_dynamic_image(img).await;
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
        }
    }

    async fn draw_img(&mut self, img_buffer: &[u8]) {
        let img = image::load_from_memory(img_buffer).unwrap();
        self.write_dynamic_image(img).await
    }

    async fn draw_line(&mut self, color: Color, height: u32) {
        self.draw_patterned_line(color, height, LinePattern::Solid)
            .await
    }

    async fn draw_patterned_line(&mut self, color: Color, height: u32, pattern: LinePattern) {
        let width = self.dimensions().width;
        let mut buffer = Vec::with_capacity((height * width).try_into().unwrap());

        for _row in 0..height {
            for col in 0..width {
                let should_draw = match pattern {
                    LinePattern::Solid => true,
                    LinePattern::Dashed => (col / 4) % 2 == 0, // 4 pixels on, 4 pixels off
                    LinePattern::Dotted => col % 4 == 0,       // 1 pixel on, 3 pixels off
                };

                if should_draw {
                    buffer.push(color.rgb());
                } else {
                    buffer.push((0, 0, 0)); // Black background
                }
            }
        }

        self.write_buffer(buffer).await
    }
}

/// Sigil-Hvnt3r: how long a new alert takes over the whole screen (flashing) before it
/// shrinks to a banner over the top of the stock menus.
const ALERT_FULLSCREEN: Duration = Duration::from_secs(30);
const BANNER_HEIGHT: u32 = 46;

fn severity_label(event_type: EventType) -> &'static str {
    match event_type {
        EventType::High => "HIGH ALERT",
        EventType::Medium => "MEDIUM ALERT",
        EventType::Low => "LOW ALERT",
        EventType::Informational => "INFO",
    }
}

/// The alert, as rows of pixels `width` wide: the full screen when `full`, else a banner.
pub fn render_alert(
    dims: Dimensions,
    event_type: EventType,
    message: &str,
    full: bool,
    invert: bool,
) -> Vec<(u8, u8, u8)> {
    let width = dims.width;
    let height = if full {
        dims.height
    } else {
        BANNER_HEIGHT.min(dims.height)
    };
    let (mut bg, _) = display_style_from_state(DisplayState::WarningDetected { event_type }, false);
    let mut fg = match event_type {
        EventType::High => Color::White,
        _ => Color::Black,
    };
    if invert {
        std::mem::swap(&mut bg, &mut fg);
    }
    let (bg, fg) = (bg.rgb(), fg.rgb());
    let mut buf = vec![bg; (width * height) as usize];
    let centre = |text: &str, scale: u32| width.saturating_sub(font::text_width(text, scale)) / 2;

    let title = "STINGRAY?";
    font::draw_text(&mut buf, width, centre(title, 2), 3, title, 2, fg);
    let label = severity_label(event_type);
    font::draw_text(&mut buf, width, centre(label, 1), 20, label, 1, fg);

    let cols = (width / 6) as usize;
    let max_lines = ((height.saturating_sub(30 + if full { 10 } else { 0 })) / 8) as usize;
    for (i, line) in font::wrap(message, cols, max_lines).iter().enumerate() {
        font::draw_text(&mut buf, width, 1, 30 + i as u32 * 8, line, 1, fg);
    }
    if full {
        let foot = "SIGIL-HVNT3R";
        font::draw_text(&mut buf, width, centre(foot, 1), height - 9, foot, 1, fg);
    }
    buf
}

pub fn update_ui(
    task_tracker: &TaskTracker,
    config: &config::Config,
    mut fb: impl GenericFramebuffer,
    shutdown_token: CancellationToken,
    mut ui_update_rx: Receiver<DisplayState>,
) {
    static IMAGE_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/images/");
    let display_level = config.ui_level;
    if display_level == UiLevel::Invisible {
        info!("Invisible mode, not spawning UI.");
        return;
    }

    let colorblind_mode = config.colorblind_mode;
    let mut display_style = display_style_from_state(DisplayState::Recording, colorblind_mode);
    // Sigil-Hvnt3r: the warning being shown, and when it (or a worse one) arrived.
    let mut warning: Option<(EventType, Instant)> = None;

    task_tracker.spawn(async move {
        // this feels wrong, is there a more rusty way to do this?
        let mut img: Option<&[u8]> = None;
        if display_level == UiLevel::Demo {
            img = Some(
                IMAGE_DIR
                    .get_file("orca.gif")
                    .expect("failed to read orca.gif")
                    .contents(),
            );
        } else if display_level == UiLevel::EffLogo {
            img = Some(
                IMAGE_DIR
                    .get_file("eff.png")
                    .expect("failed to read eff.png")
                    .contents(),
            );
        }
        loop {
            if shutdown_token.is_cancelled() {
                info!("received UI shutdown");
                break;
            }
            match ui_update_rx.try_recv() {
                Ok(state) => {
                    display_style = display_style_from_state(state, colorblind_mode);
                    warning = match state {
                        DisplayState::WarningDetected { event_type }
                            if event_type > EventType::Informational =>
                        {
                            match warning {
                                Some((prev, since)) if prev >= event_type => Some((prev, since)),
                                _ => Some((event_type, Instant::now())),
                            }
                        }
                        _ => None,
                    };
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
                Err(e) => error!("error receiving framebuffer update message: {e}"),
            }

            let mut status_bar_height = 2;
            match display_level {
                UiLevel::Demo => fb.draw_gif(img.unwrap()).await,
                UiLevel::EffLogo => fb.draw_img(img.unwrap()).await,
                UiLevel::HighVisibility => {
                    status_bar_height = fb.dimensions().height;
                }
                UiLevel::TransFlag => {
                    fb.draw_line(Color::Cyan, 128).await;
                    fb.draw_line(Color::Pink, 102).await;
                    fb.draw_line(Color::White, 76).await;
                    fb.draw_line(Color::Pink, 50).await;
                    fb.draw_line(Color::Cyan, 25).await;
                }
                // UiLevel::Subtle (1) and anything else: just the status bar line
                _ => {}
            };
            if let Some((event_type, since)) = warning {
                let message = match crate::sigil::global() {
                    Some(hub) => hub.worst_alert().await.map(|a| a.message),
                    None => None,
                }
                .unwrap_or_default();
                let elapsed = since.elapsed();
                let full = elapsed < ALERT_FULLSCREEN;
                let invert = full && elapsed.as_secs() % 2 == 1;
                fb.write_buffer(render_alert(
                    fb.dimensions(),
                    event_type,
                    &message,
                    full,
                    invert,
                ))
                .await;
            } else {
                let (color, pattern) = display_style;
                fb.draw_patterned_line(color, status_bar_height, pattern)
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(REFRESH_RATE)).await;
        }
    });
}

#[cfg(test)]
mod sigil_test {
    use super::*;

    /// `SIGIL_PREVIEW=dir cargo test -p rayhunter-daemon alert_preview` writes the alert screens as PNGs.
    #[test]
    fn alert_preview() {
        let dims = Dimensions {
            width: 128,
            height: 128,
        };
        let msg = "Identity (IMSI or IMEI) requested in suspicious manner (packet 1234)";
        for (name, t, full, inv) in [
            ("high_full", EventType::High, true, false),
            ("high_full_flash", EventType::High, true, true),
            ("high_banner", EventType::High, false, false),
            ("medium_banner", EventType::Medium, false, false),
            ("low_banner", EventType::Low, false, false),
        ] {
            let buf = render_alert(dims, t, msg, full, inv);
            assert_eq!(buf.len() as u32 % dims.width, 0);
            let Ok(dir) = std::env::var("SIGIL_PREVIEW") else {
                continue;
            };
            let h = buf.len() as u32 / dims.width;
            let mut img = image::RgbImage::new(dims.width, h);
            for (i, (r, g, b)) in buf.into_iter().enumerate() {
                img.put_pixel(
                    i as u32 % dims.width,
                    i as u32 / dims.width,
                    image::Rgb([r, g, b]),
                );
            }
            image::DynamicImage::ImageRgb8(img)
                .resize(dims.width * 3, h * 3, image::imageops::FilterType::Nearest)
                .save(format!("{dir}/{name}.png"))
                .unwrap();
        }
    }
}
