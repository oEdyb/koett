//! One line-icon set, drawn here because icon themes differ on every desktop.
use gtk4::{self as gtk, prelude::*};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy)]
pub enum Icon {
    History,
    Words,
    Microphone,
    Model,
    Keyboard,
    Pen,
    Sliders,
    #[cfg(feature = "ask")]
    Screen,
    More,
    Close,
    Check,
    Bug,
    RadioOn,
    RadioOff,
    Dot,
    Stop,
}

type Drawn = Result<(), gtk::cairo::Error>;

pub fn icon(icon: Icon, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.set_can_target(false);
    area.set_draw_func(move |area, context, width, height| {
        #[allow(deprecated)]
        let color = area.style_context().color();
        context.set_source_rgba(
            color.red().into(),
            color.green().into(),
            color.blue().into(),
            color.alpha().into(),
        );
        let side = f64::from(width.min(height));
        context.scale(side / 24.0, side / 24.0);
        context.set_line_width(if size > 20 { 1.6 } else { 1.9 });
        context.set_line_cap(gtk::cairo::LineCap::Round);
        context.set_line_join(gtk::cairo::LineJoin::Round);
        let _ = draw(icon, context);
    });
    area
}

fn rounded(context: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    context.new_sub_path();
    context.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    context.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    context.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    context.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    context.close_path();
}

fn lines(context: &gtk::cairo::Context, segments: &[&[(f64, f64)]]) {
    for segment in segments {
        for (index, (x, y)) in segment.iter().enumerate() {
            if index == 0 {
                context.move_to(*x, *y);
            } else {
                context.line_to(*x, *y);
            }
        }
    }
}

fn draw(icon: Icon, context: &gtk::cairo::Context) -> Drawn {
    match icon {
        Icon::History => {
            context.arc(12.0, 12.0, 9.0, 0.0, TAU);
            context.new_sub_path();
            lines(context, &[&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.0)]]);
            context.stroke()
        }
        Icon::Words => {
            lines(
                context,
                &[
                    &[(3.0, 18.0), (8.0, 6.0), (13.0, 18.0)],
                    &[(4.7, 14.0), (11.3, 14.0)],
                    &[(21.0, 11.0), (21.0, 18.0)],
                ],
            );
            context.new_sub_path();
            context.arc(18.0, 14.5, 3.0, 0.0, TAU);
            context.stroke()
        }
        Icon::Microphone => {
            rounded(context, 9.0, 3.0, 6.0, 11.0, 3.0);
            context.new_sub_path();
            context.arc(12.0, 11.0, 7.0, 0.0, PI);
            lines(context, &[&[(12.0, 18.0), (12.0, 21.0)]]);
            context.stroke()
        }
        Icon::Model => {
            rounded(context, 6.0, 6.0, 12.0, 12.0, 2.0);
            for at in [9.5, 14.5] {
                lines(
                    context,
                    &[
                        &[(at, 2.5), (at, 6.0)],
                        &[(at, 18.0), (at, 21.5)],
                        &[(2.5, at), (6.0, at)],
                        &[(18.0, at), (21.5, at)],
                    ],
                );
            }
            context.stroke()
        }
        Icon::Keyboard => {
            rounded(context, 2.5, 6.0, 19.0, 12.0, 2.0);
            lines(context, &[&[(8.5, 14.3), (15.5, 14.3)]]);
            for x in [6.8, 12.0, 17.2] {
                lines(context, &[&[(x, 10.0), (x, 10.0)]]);
            }
            context.stroke()
        }
        Icon::Pen => {
            lines(
                context,
                &[
                    &[(4.0, 20.0), (5.2, 15.4), (16.6, 4.0), (20.0, 7.4)],
                    &[(20.0, 7.4), (8.6, 18.8), (4.0, 20.0)],
                    &[(13.6, 7.0), (17.0, 10.4)],
                ],
            );
            context.stroke()
        }
        Icon::Sliders => {
            for (y, knob) in [(6.0, 15.5), (12.0, 8.5), (18.0, 13.5)] {
                lines(
                    context,
                    &[&[(3.5, y), (knob - 2.2, y)], &[(knob + 2.2, y), (20.5, y)]],
                );
                context.new_sub_path();
                context.arc(knob, y, 2.2, 0.0, TAU);
            }
            context.stroke()
        }
        #[cfg(feature = "ask")]
        Icon::Screen => {
            rounded(context, 3.0, 4.0, 18.0, 12.5, 2.0);
            lines(
                context,
                &[&[(12.0, 16.5), (12.0, 20.5)], &[(8.0, 20.5), (16.0, 20.5)]],
            );
            context.stroke()
        }
        Icon::More => {
            for x in [5.5, 12.0, 18.5] {
                context.new_sub_path();
                context.arc(x, 12.0, 1.6, 0.0, TAU);
            }
            context.fill()
        }
        Icon::RadioOff | Icon::RadioOn => {
            context.arc(12.0, 12.0, 9.0, 0.0, TAU);
            context.stroke()?;
            if matches!(icon, Icon::RadioOn) {
                context.arc(12.0, 12.0, 4.6, 0.0, TAU);
                context.fill()?;
            }
            Ok(())
        }
        Icon::Dot => {
            context.arc(12.0, 12.0, 7.0, 0.0, TAU);
            context.fill()
        }
        Icon::Stop => {
            rounded(context, 6.0, 6.0, 12.0, 12.0, 2.5);
            context.fill()
        }
        Icon::Close => {
            lines(
                context,
                &[&[(6.0, 6.0), (18.0, 18.0)], &[(18.0, 6.0), (6.0, 18.0)]],
            );
            context.stroke()
        }
        Icon::Check => {
            lines(context, &[&[(5.0, 12.5), (10.0, 17.5), (19.0, 7.0)]]);
            context.stroke()
        }
        Icon::Bug => {
            rounded(context, 7.5, 8.5, 9.0, 12.0, 4.5);
            context.new_sub_path();
            context.arc(12.0, 8.0, 3.4, PI, TAU);
            lines(
                context,
                &[
                    &[(12.0, 12.5), (12.0, 20.5)],
                    &[(8.9, 5.6), (7.2, 3.2)],
                    &[(15.1, 5.6), (16.8, 3.2)],
                    &[(7.5, 14.0), (3.0, 14.0)],
                    &[(16.5, 14.0), (21.0, 14.0)],
                    &[(7.7, 10.8), (4.2, 8.4)],
                    &[(16.3, 10.8), (19.8, 8.4)],
                    &[(8.0, 17.4), (4.2, 20.2)],
                    &[(16.0, 17.4), (19.8, 20.2)],
                ],
            );
            context.stroke()
        }
    }
}
