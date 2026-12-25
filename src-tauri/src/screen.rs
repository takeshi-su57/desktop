//! Eyes: displays and screenshots, with where each one sits on the desktop.

use base64::{Engine, prelude::BASE64_STANDARD};
use image::{DynamicImage, RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::Serialize;
use std::{sync::Arc, time::Instant};
use xcap::Monitor;

/// Longest side of a capture. Larger images cost more and help a model little.
const MAX_SIDE: u32 = 1568;
const JPEG_QUALITY: u8 = 80;
/// Half the side of the square around a point that must still look the same.
const NEAR: u32 = 24;
/// The smallest side, in capture pixels, of a part to look at more closely.
const SMALLEST_PART: u32 = 16;

#[derive(Clone, Debug, Serialize)]
pub struct DisplayInfo {
    pub id: u32,
    pub label: String,
    pub primary: bool,
}

/// What the window or the agent gets to see.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    pub id: String,
    pub display_id: u32,
    /// Size of the image in pixels: action points are inside it.
    pub width: u32,
    pub height: u32,
    /// JPEG as a `data:` URL.
    pub image: String,
}

/// What is kept about the newest capture, to place an action on the screen.
#[derive(Clone, Debug)]
pub struct Frame {
    pub capture_id: String,
    pub taken_at: Instant,
    pub width: u32,
    pub height: u32,
    /// What the picture shows, in physical desktop pixels: the display, or
    /// the part of it that was asked for.
    pub screen: Area,
    /// The part that was asked for, when it is not the whole display.
    pub part: Option<Area>,
    pub picture: Arc<RgbImage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    /// Where `part` begins in this area, when all of it is inside.
    fn inside(&self, part: &Self) -> Option<(u32, u32)> {
        let left = u32::try_from(part.x.checked_sub(self.x)?).ok()?;
        let top = u32::try_from(part.y.checked_sub(self.y)?).ok()?;
        let fits = part.width > 0
            && part.height > 0
            && left.checked_add(part.width)? <= self.width
            && top.checked_add(part.height)? <= self.height;
        fits.then_some((left, top))
    }
}

impl Frame {
    /// A pixel of the capture to the physical screen pixel under its middle.
    pub fn to_screen(&self, x: u32, y: u32) -> Option<(i32, i32)> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let scale = |at: u32, from: u32, to: u32| {
            let pixel = (2 * u64::from(at) + 1) * u64::from(to) / (2 * u64::from(from));
            i32::try_from(pixel).ok()
        };
        Some((
            self.screen.x + scale(x, self.width, self.screen.width)?,
            self.screen.y + scale(y, self.height, self.screen.height)?,
        ))
    }

    /// The screen under a rectangle of the capture, to look at it more closely.
    /// None when it is not inside the capture, or too small to show.
    pub fn part(&self, x: u32, y: u32, width: u32, height: u32) -> Option<Area> {
        let (right, bottom) = (x.checked_add(width)?, y.checked_add(height)?);
        if width < SMALLEST_PART || height < SMALLEST_PART {
            return None;
        }
        if right > self.width || bottom > self.height {
            return None;
        }
        let scale = |at: u32, from: u32, to: u32| {
            u32::try_from(u64::from(at) * u64::from(to) / u64::from(from)).ok()
        };
        let (left, top) =
            (scale(x, self.width, self.screen.width)?, scale(y, self.height, self.screen.height)?);
        let (right, bottom) = (
            scale(right, self.width, self.screen.width)?,
            scale(bottom, self.height, self.screen.height)?,
        );
        Some(Area {
            x: self.screen.x + i32::try_from(left).ok()?,
            y: self.screen.y + i32::try_from(top).ok()?,
            width: (right - left).max(1),
            height: (bottom - top).max(1),
        })
    }

    /// Whether something on the screen is still on its way between this
    /// picture and `now`: a page that loads, a window that opens, a menu that
    /// unfolds. Much finer than `changed`, and still blind to a blinking
    /// cursor or a clock.
    pub fn moving(&self, now: &Self) -> bool {
        if (self.width, self.height, self.screen) != (now.width, now.height, now.screen) {
            return true;
        }
        let (mut seen, mut different) = (0_u64, 0_u64);
        // Every second pixel either way says the same and takes a quarter of the time.
        for y in (0..self.height).step_by(2) {
            for x in (0..self.width).step_by(2) {
                let (a, b) = (self.picture.get_pixel(x, y), now.picture.get_pixel(x, y));
                seen += 1;
                different += u64::from(a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 40));
            }
        }
        different * 200 > seen
    }

    /// The picture for the window or the agent.
    pub fn capture(&self, display_id: u32) -> Result<Capture, String> {
        Ok(Capture {
            id: self.capture_id.clone(),
            display_id,
            width: self.width,
            height: self.height,
            image: encode(&self.picture, JPEG_QUALITY)?,
        })
    }

    /// Whether `now` shows something else: around a point, or anywhere when
    /// there is none (another window in front, say). Small changes (a clock, a
    /// blinking cursor) do not count.
    pub fn changed(&self, now: &Self, point: Option<(u32, u32)>) -> bool {
        if (self.width, self.height, self.screen) != (now.width, now.height, now.screen) {
            return true;
        }
        let (xs, ys) = match point {
            Some((x, y)) => (
                x.saturating_sub(NEAR)..(x + NEAR).min(self.width),
                y.saturating_sub(NEAR)..(y + NEAR).min(self.height),
            ),
            None => (0..self.width, 0..self.height),
        };
        let (mut seen, mut different) = (0_u64, 0_u64);
        for y in ys {
            for x in xs.clone() {
                let (a, b) = (self.picture.get_pixel(x, y), now.picture.get_pixel(x, y));
                seen += 1;
                different += u64::from(a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 40));
            }
        }
        different * 4 > seen
    }
}

fn failed(err: xcap::XCapError) -> String {
    format!("The screen could not be read: {err}")
}

pub fn list_displays() -> Result<Vec<DisplayInfo>, String> {
    let monitors = Monitor::all().map_err(failed)?;
    monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            let label = monitor.friendly_name().unwrap_or_default();
            Ok(DisplayInfo {
                id: monitor.id().map_err(failed)?,
                label: if label.is_empty() { format!("Display {}", index + 1) } else { label },
                primary: monitor.is_primary().unwrap_or(false),
            })
        })
        .collect()
}

/// The display as it is now, or a `part` of it (in physical desktop pixels),
/// which then fills the picture. Not yet a JPEG: see `Frame::capture`.
pub fn look(display_id: u32, part: Option<Area>) -> Result<Frame, String> {
    let (screen, taken_at, picture) = take(display_id, MAX_SIDE, part)?;
    let (width, height) = picture.dimensions();
    Ok(Frame {
        capture_id: uuid::Uuid::new_v4().to_string(),
        taken_at,
        width,
        height,
        screen,
        part,
        picture: Arc::new(picture),
    })
}

pub fn capture(display_id: u32) -> Result<(Capture, Frame), String> {
    let frame = look(display_id, None)?;
    Ok((frame.capture(display_id)?, frame))
}

/// Longest side of what the device room sees: enough to follow, cheap to send.
const PREVIEW_SIDE: u32 = 1280;
const PREVIEW_QUALITY: u8 = 60;

/// What the device room sees (room.rs). Never used to decide an action.
#[derive(Clone, Debug)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// JPEG as a `data:` URL.
    pub image: String,
}

pub fn preview(display_id: u32) -> Result<Preview, String> {
    let (_, _, picture) = take(display_id, PREVIEW_SIDE, None)?;
    let (width, height) = picture.dimensions();
    Ok(Preview { width, height, image: encode(&picture, PREVIEW_QUALITY)? })
}

/// The display as it is now, or a part of it, no larger than `side` either way.
fn take(
    display_id: u32,
    side: u32,
    part: Option<Area>,
) -> Result<(Area, Instant, RgbImage), String> {
    let monitor = Monitor::all()
        .map_err(failed)?
        .into_iter()
        .find(|monitor| monitor.id().is_ok_and(|id| id == display_id))
        .ok_or("That display is not connected.")?;
    let (x, y) = origin(&monitor)?;
    let taken_at = Instant::now();
    let shot = monitor.capture_image().map_err(failed)?;
    let display = Area { x, y, width: shot.width(), height: shot.height() };
    if display.width == 0 || display.height == 0 {
        return Err("The screen could not be read: the picture is empty.".to_owned());
    }
    let mut picture = DynamicImage::ImageRgba8(shot);
    let screen = match part {
        None => display,
        Some(part) => {
            let (left, top) = display
                .inside(&part)
                .ok_or("That part is not on the display any more: look at all of it again.")?;
            picture = picture.crop_imm(left, top, part.width, part.height);
            part
        }
    };
    if screen.width.max(screen.height) > side {
        picture = picture.resize(side, side, FilterType::Triangle);
    }
    Ok((screen, taken_at, picture.into_rgb8()))
}

fn encode(picture: &RgbImage, quality: u8) -> Result<String, String> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode_image(picture)
        .map_err(|err| format!("The capture could not be saved: {err}"))?;
    Ok(format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(jpeg)))
}

/// The display's top left corner in physical desktop pixels.
fn origin(monitor: &Monitor) -> Result<(i32, i32), String> {
    let (x, y) = (monitor.x().map_err(failed)?, monitor.y().map_err(failed)?);
    if cfg!(target_os = "linux") {
        // xcap divides by the desktop scaling on Linux.
        let scale = monitor.scale_factor().map_err(failed)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        return Ok(((x as f32 * scale).round() as i32, (y as f32 * scale).round() as i32));
    }
    Ok((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_capture_pixels_on_the_display() {
        let frame = Frame {
            capture_id: "a".into(),
            taken_at: Instant::now(),
            width: 1568,
            height: 882,
            // A 4K display left of the main one.
            screen: Area { x: -3840, y: 100, width: 3840, height: 2160 },
            part: None,
            picture: Arc::default(),
        };
        assert_eq!(frame.to_screen(0, 0), Some((-3839, 101)));
        assert_eq!(frame.to_screen(784, 441), Some((-1919, 1181)));
        assert_eq!(frame.to_screen(1567, 881), Some((-2, 2258)));
        assert_eq!(frame.to_screen(1568, 0), None);
        assert_eq!(frame.to_screen(0, 882), None);

        // A part of it, to look at more closely, and a point in the picture of that part.
        let part = Area { x: -1920, y: 1180, width: 960, height: 538 };
        assert_eq!(frame.part(784, 441, 392, 220), Some(part));
        assert_eq!(frame.screen.inside(&part), Some((1920, 1080)));
        let closer =
            Frame { width: 960, height: 538, screen: part, part: Some(part), ..frame.clone() };
        assert_eq!(closer.to_screen(0, 0), Some((-1920, 1180)));
        assert_eq!(closer.to_screen(959, 537), Some((-961, 1717)));
        assert_eq!(frame.part(0, 0, 1568, 882), Some(frame.screen));
        for (x, y, width, height) in [(0, 0, 1569, 10), (1560, 0, 16, 16), (0, 0, 15, 100)] {
            assert_eq!(frame.part(x, y, width, height), None);
        }
        let beside = Area { x: -100, y: 100, width: 200, height: 100 };
        assert_eq!(frame.screen.inside(&beside), None);
    }

    #[test]
    fn notices_what_changed_where_it_matters() {
        let shot = |paint: &dyn Fn(u32, u32) -> bool| Frame {
            capture_id: "a".into(),
            taken_at: Instant::now(),
            width: 400,
            height: 300,
            screen: Area { x: 0, y: 0, width: 400, height: 300 },
            part: None,
            picture: Arc::new(RgbImage::from_fn(400, 300, |x, y| {
                image::Rgb([if paint(x, y) { 255 } else { 0 }; 3])
            })),
        };
        let empty = shot(&|_, _| false);
        let popup = shot(&|x, y| x > 300 && y > 200);
        let dialog = shot(&|x, _| x > 100);
        assert!(!empty.changed(&empty, None));
        assert!(popup.changed(&empty, Some((390, 290))));
        assert!(!popup.changed(&empty, Some((50, 50))));
        assert!(!popup.changed(&empty, None));
        assert!(dialog.changed(&empty, None));

        // Whether it is still on its way is asked much finer.
        let cursor = shot(&|x, y| x == 200 && (100..120).contains(&y));
        let menu = shot(&|x, y| x < 60 && y < 40);
        assert!(!empty.moving(&empty) && !empty.moving(&cursor));
        assert!(empty.moving(&menu) && empty.moving(&popup));
    }
}
