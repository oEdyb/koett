//! Numbered contact sheet: keyframes in time order, in rows on a dark canvas as
//! large as the caps allow and never past native size, each with a small number
//! chip that matches its `- #N (M:SS)` bullet. PNG decode/encode uses GDK
//! textures, so no image crate is added; cairo does the drawing.
use gtk4::{cairo, gdk, glib, prelude::*};

/// Most that Claude and Codex see without shrinking it; T3 Code re-encodes past 2000 px.
const LONG_EDGE: f64 = 2000.0;
const MAX_PIXELS: f64 = 3_750_000.0;
const GUTTER: f64 = 6.0;
const CHIP: f64 = 24.0;
const INSET: f64 = 5.0;

fn decode(png: &[u8]) -> Result<cairo::ImageSurface, String> {
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from(png))
        .map_err(|error| format!("could not read screenshot: {error}"))?;
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, texture.width(), texture.height())
            .map_err(|error| format!("could not allocate image: {error}"))?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface
            .data()
            .map_err(|error| format!("could not access image: {error}"))?;
        // GDK's default download format is cairo's native ARGB32 layout.
        texture.download(&mut data, stride);
    }
    surface.mark_dirty();
    Ok(surface)
}

fn encode(mut surface: cairo::ImageSurface) -> Result<Vec<u8>, String> {
    surface.flush();
    let (width, height, stride) = (surface.width(), surface.height(), surface.stride());
    let data = surface
        .data()
        .map_err(|error| format!("could not access image: {error}"))?
        .to_vec();
    let texture = gdk::MemoryTexture::new(
        width,
        height,
        gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(data),
        stride as usize,
    );
    Ok(texture.save_to_png_bytes().to_vec())
}

pub fn png_size(png: &[u8]) -> Result<(i32, i32), String> {
    // IHDR width/height follow the 8-byte signature and 8-byte chunk header.
    if png.len() < 24 || !png.starts_with(b"\x89PNG") {
        return Err("screenshot is not a PNG".into());
    }
    let read = |at: usize| i32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Ok((read(16), read(20)))
}

pub fn crop(png: &[u8], x: i32, y: i32, width: i32, height: i32) -> Result<Vec<u8>, String> {
    let source = decode(png)?;
    let target = cairo::ImageSurface::create(cairo::Format::ARgb32, width.max(1), height.max(1))
        .map_err(|error| error.to_string())?;
    let context = cairo::Context::new(&target).map_err(|error| error.to_string())?;
    context
        .set_source_surface(&source, -f64::from(x), -f64::from(y))
        .map_err(|error| error.to_string())?;
    context.paint().map_err(|error| error.to_string())?;
    drop(context);
    encode(target)
}

/// Logical crop around the ink: its bounding box plus 40 px, at least 45% of
/// the monitor each way for context, clamped to the monitor.
fn ink_crop(logical: (i32, i32), strokes: &[Vec<(f64, f64)>]) -> (f64, f64, f64, f64) {
    let (width, height) = (f64::from(logical.0), f64::from(logical.1));
    let mut bounds = (width, height, 0.0_f64, 0.0_f64);
    for &(x, y) in strokes.iter().flatten() {
        bounds = (
            bounds.0.min(x),
            bounds.1.min(y),
            bounds.2.max(x),
            bounds.3.max(y),
        );
    }
    if bounds.0 > bounds.2 {
        return (0.0, 0.0, width, height);
    }
    let crop_width = (bounds.2 - bounds.0 + 80.0).max(width * 0.45).min(width);
    let crop_height = (bounds.3 - bounds.1 + 80.0).max(height * 0.45).min(height);
    (
        ((bounds.0 + bounds.2 - crop_width) / 2.0).clamp(0.0, width - crop_width),
        ((bounds.1 + bounds.3 - crop_height) / 2.0).clamp(0.0, height - crop_height),
        crop_width,
        crop_height,
    )
}

/// Crops a monitor capture (any pixel scale) to the sketch's ink and context.
pub fn crop_to_ink(
    png: &[u8],
    logical: (i32, i32),
    strokes: &[Vec<(f64, f64)>],
) -> Result<Vec<u8>, String> {
    if logical.0 <= 0 || logical.1 <= 0 {
        return Ok(png.to_vec());
    }
    let (width, height) = png_size(png)?;
    let (x, y, crop_width, crop_height) = ink_crop(logical, strokes);
    let scale_x = f64::from(width) / f64::from(logical.0);
    let scale_y = f64::from(height) / f64::from(logical.1);
    let left = (x * scale_x).floor() as i32;
    let top = (y * scale_y).floor() as i32;
    let right = (((x + crop_width) * scale_x).ceil() as i32).min(width);
    let bottom = (((y + crop_height) * scale_y).ceil() as i32).min(height);
    crop(png, left, top, right - left, bottom - top)
}

/// Rows of frame indices plus each row's height.
type Rows = Vec<(Vec<usize>, f64)>;

/// Rows at most `width` wide. No tile passes its native size, and a short last
/// row stays as tall as the row above it.
fn layout(sizes: &[(f64, f64)], columns: usize, width: f64) -> Rows {
    let mut above = f64::INFINITY;
    (0..sizes.len())
        .collect::<Vec<_>>()
        .chunks(columns)
        .map(|row| {
            let aspects: f64 = row
                .iter()
                .map(|&index| sizes[index].0 / sizes[index].1)
                .sum();
            let native = row
                .iter()
                .map(|&index| sizes[index].1)
                .fold(f64::INFINITY, f64::min);
            let mut height = ((width - GUTTER * (row.len() as f64 + 1.0)) / aspects).min(native);
            if row.len() < columns {
                height = height.min(above);
            }
            above = height;
            (row.to_vec(), height)
        })
        .collect()
}

fn canvas_size(sizes: &[(f64, f64)], rows: &Rows) -> (f64, f64) {
    rows.iter()
        .fold((0.0, GUTTER), |(width, height), (row, tall)| {
            let tiles: f64 = row
                .iter()
                .map(|&index| sizes[index].0 / sizes[index].1 * tall)
                .sum();
            let row_width = tiles + GUTTER * (row.len() as f64 + 1.0);
            (row_width.max(width), height + tall + GUTTER)
        })
}

/// The layout within the caps whose most shrunken tile is shrunk the least.
fn fit(sizes: &[(f64, f64)]) -> Rows {
    let mut best = (0.0, Rows::new());
    for columns in 1..=sizes.len() {
        let mut rows = layout(sizes, columns, LONG_EDGE);
        for _ in 0..16 {
            let (width, height) = canvas_size(sizes, &rows);
            let shrink = (LONG_EDGE / height).min((MAX_PIXELS / (width * height)).sqrt());
            if shrink >= 1.0 {
                break;
            }
            rows = layout(sizes, columns, width * shrink * 0.999);
        }
        let scale = rows
            .iter()
            .flat_map(|(row, tall)| row.iter().map(move |&index| tall / sizes[index].1))
            .fold(f64::INFINITY, f64::min);
        if scale > best.0 {
            best = (scale, rows);
        }
    }
    best.1
}

fn chip(context: &cairo::Context, x: f64, y: f64, number: usize) -> Result<(), cairo::Error> {
    let label = number.to_string();
    context.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    context.set_font_size(15.0);
    let extents = context.text_extents(&label)?;
    let width = CHIP.max(extents.x_advance() + 10.0);
    let radius = 5.0;
    context.new_sub_path();
    context.arc(
        x + width - radius,
        y + radius,
        radius,
        -90f64.to_radians(),
        0.0,
    );
    context.arc(
        x + width - radius,
        y + CHIP - radius,
        radius,
        0.0,
        90f64.to_radians(),
    );
    context.arc(
        x + radius,
        y + CHIP - radius,
        radius,
        90f64.to_radians(),
        180f64.to_radians(),
    );
    context.arc(
        x + radius,
        y + radius,
        radius,
        180f64.to_radians(),
        270f64.to_radians(),
    );
    context.close_path();
    context.set_source_rgb(1.0, 1.0, 1.0);
    context.fill_preserve()?;
    context.set_source_rgba(0.0, 0.0, 0.0, 0.7);
    context.set_line_width(1.5);
    context.stroke()?;
    context.set_source_rgb(0.0, 0.0, 0.0);
    context.move_to(
        x + (width - extents.x_advance()) / 2.0,
        y + (CHIP + extents.height()) / 2.0,
    );
    context.show_text(&label)
}

/// Builds the contact sheet PNG from keyframe PNGs in time order.
pub fn contact_sheet(frames: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    if frames.is_empty() {
        return Err("no keyframes".into());
    }
    let images = frames
        .iter()
        .map(|png| decode(png))
        .collect::<Result<Vec<_>, _>>()?;
    let sizes: Vec<(f64, f64)> = images
        .iter()
        .map(|image| (f64::from(image.width()), f64::from(image.height())))
        .collect();
    let rows = fit(&sizes);
    let (width, height) = canvas_size(&sizes, &rows);
    let canvas = cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
        .map_err(|error| error.to_string())?;
    let context = cairo::Context::new(&canvas).map_err(|error| error.to_string())?;
    let drawn = (|| -> Result<(), cairo::Error> {
        context.set_source_rgb(0.09, 0.09, 0.1);
        context.paint()?;
        let mut y = GUTTER;
        for (row, row_height) in &rows {
            let mut x = GUTTER;
            for index in row {
                let image = &images[*index];
                let tile_width = sizes[*index].0 / sizes[*index].1 * row_height;
                context.save()?;
                context.rectangle(x, y, tile_width, *row_height);
                context.clip();
                context.translate(x, y);
                context.scale(
                    tile_width / f64::from(image.width()),
                    row_height / f64::from(image.height()),
                );
                context.set_source_surface(image, 0.0, 0.0)?;
                context.source().set_filter(cairo::Filter::Good);
                context.paint()?;
                context.restore()?;
                chip(&context, x + INSET, y + INSET, index + 1)?;
                x += tile_width + GUTTER;
            }
            y += row_height + GUTTER;
        }
        Ok(())
    })();
    drawn.map_err(|error| format!("could not draw contact sheet: {error}"))?;
    drop(context);
    encode(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: i32, height: i32, shade: f64) -> Vec<u8> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
        let context = cairo::Context::new(&surface).unwrap();
        context.set_source_rgb(shade, shade, shade);
        context.paint().unwrap();
        drop(context);
        encode(surface).unwrap()
    }

    #[test]
    fn ink_crop_keeps_context_and_stays_on_the_monitor() {
        assert_eq!(
            ink_crop((1000, 800), &[vec![(0.0, 0.0)]]),
            (0.0, 0.0, 450.0, 360.0)
        );
        assert_eq!(
            ink_crop((1000, 800), &[vec![(100.0, 100.0), (900.0, 700.0)]]),
            (60.0, 60.0, 880.0, 680.0)
        );
        assert_eq!(ink_crop((1000, 800), &[]), (0.0, 0.0, 1000.0, 800.0));
    }

    #[test]
    fn ink_crop_maps_fractional_scale_to_pixels() {
        let frame = solid(1250, 1000, 0.5);
        let cropped = crop_to_ink(&frame, (1000, 800), &[vec![(500.0, 400.0)]]).unwrap();
        assert_eq!(png_size(&cropped).unwrap(), (564, 450));
    }

    #[test]
    fn layout_respects_the_caps_and_native_size() {
        for size in [(1152.0, 648.0), (2560.0, 1440.0), (900.0, 1600.0)] {
            for count in [1, 2, 3, 5, 7, 13, 20] {
                let sizes = vec![size; count];
                let rows = fit(&sizes);
                let (width, height) = canvas_size(&sizes, &rows);
                let case = format!("{count} of {size:?}: {width}x{height}");
                assert!(width.max(height).floor() <= LONG_EDGE, "{case}");
                assert!(width * height <= MAX_PIXELS + 1.0, "{case}");
                assert_eq!(rows.iter().map(|(row, _)| row.len()).sum::<usize>(), count);
                for (_, tall) in &rows {
                    assert!(*tall <= size.1 && (tall - rows[0].1).abs() < 1.0, "{case}");
                }
            }
        }
    }

    #[test]
    fn mixed_shapes_stay_within_the_caps() {
        let sizes = [
            (2560.0, 1440.0),
            (648.0, 1152.0),
            (1152.0, 648.0),
            (2000.0, 648.0),
            (300.0, 200.0),
        ];
        let (width, height) = canvas_size(&sizes, &fit(&sizes));
        assert!(width <= LONG_EDGE && height <= LONG_EDGE && width * height <= MAX_PIXELS);
    }

    #[test]
    fn crop_and_sheet_round_trip_through_png() {
        let frame = solid(320, 180, 0.8);
        assert_eq!(png_size(&frame).unwrap(), (320, 180));
        let cropped = crop(&frame, 10, 20, 100, 50).unwrap();
        assert_eq!(png_size(&cropped).unwrap(), (100, 50));
        let sheet = contact_sheet(&[frame.clone(), solid(180, 320, 0.2), frame]).unwrap();
        let (width, height) = png_size(&sheet).unwrap();
        assert!(width > 0 && width <= 2000 && height > 0 && height <= 2000);
    }
}
