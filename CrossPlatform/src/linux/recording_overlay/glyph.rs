//! Glyphs at the left end of a row centred on `cy`.
use super::paint::{Palette, Rgb, rgb, rgba};
use gtk4 as gtk;

pub(super) fn spinner(
    context: &gtk::cairo::Context,
    cy: f64,
    spin: f64,
    color: Rgb,
    palette: &Palette,
) -> Result<(), gtk::cairo::Error> {
    rgba(context, palette.dim, 1.0);
    context.set_line_width(2.0);
    context.arc(23.0, cy, 6.0, 0.0, std::f64::consts::TAU);
    context.stroke()?;
    rgb(context, color);
    context.set_line_cap(gtk::cairo::LineCap::Round);
    context.arc(23.0, cy, 6.0, spin, spin + 1.6);
    context.stroke()
}

pub(super) fn warning(
    context: &gtk::cairo::Context,
    cy: f64,
    color: Rgb,
) -> Result<(), gtk::cairo::Error> {
    rgb(context, color);
    context.set_line_cap(gtk::cairo::LineCap::Round);
    context.set_line_join(gtk::cairo::LineJoin::Round);
    context.set_line_width(1.8);
    context.move_to(23.0, cy - 7.0);
    context.line_to(30.0, cy + 6.0);
    context.line_to(16.0, cy + 6.0);
    context.close_path();
    context.move_to(23.0, cy - 2.0);
    context.line_to(23.0, cy + 1.5);
    context.stroke()?;
    context.arc(23.0, cy + 3.8, 1.0, 0.0, std::f64::consts::TAU);
    context.fill()
}
