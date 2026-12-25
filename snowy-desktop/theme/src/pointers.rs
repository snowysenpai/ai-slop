//! Mouse pointers in the manner of Windows: white with a thin black edge.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use cairo::{Context, Format, ImageSurface, LineCap, LineJoin};

use crate::Failed;

/// The sizes in Settings. Drawings are made for the first.
const SIZES: [u32; 6] = [24, 32, 36, 48, 64, 96];
/// Width and height of a drawing at the first size.
const CANVAS: f64 = 32.0;
const FRAMES: u32 = 30;
const FRAME_MILLIS: u32 = 33;

type Draw = fn(&Context, f64) -> Result<(), cairo::Error>;

struct Pointer {
    /// The first is the file, the others lead to it.
    names: &'static [&'static str],
    hotspot: (f64, f64),
    animated: bool,
    draw: Draw,
}

const fn still(names: &'static [&'static str], hotspot: (f64, f64), draw: Draw) -> Pointer {
    Pointer { names, hotspot, animated: false, draw }
}

const POINTERS: [Pointer; 20] = [
    still(&["default", "left_ptr", "arrow", "top_left_arrow", "context-menu", "wayland-cursor", "x-cursor", "right_ptr"], (1.0, 1.0), |cr, _| arrow(cr)),
    still(&["pointer", "hand1", "hand2", "pointing_hand", "link-hand", "e29285e634086352946a0e7090d73106", "9d800788f1b08800ae810202380a0822"], (8.0, 1.0), |cr, _| hand(cr)),
    still(&["text", "ibeam", "xterm"], (16.0, 16.0), |cr, _| beam(cr)),
    still(&["vertical-text"], (16.0, 16.0), |cr, _| turned(cr, FRAC_PI_2, beam)),
    still(&["crosshair", "cross", "tcross", "cell", "plus", "color-picker"], (16.0, 16.0), |cr, _| cross(cr)),
    still(&["ew-resize", "e-resize", "w-resize", "col-resize", "sb_h_double_arrow", "h_double_arrow", "size_hor", "size-hor", "left_side", "right_side", "split_h", "14fef782d02440884392942c11205230", "028006030e0e7ebffc7f7070c0600140"], (16.0, 16.0), |cr, _| double(cr)),
    still(&["ns-resize", "n-resize", "s-resize", "row-resize", "sb_v_double_arrow", "v_double_arrow", "size_ver", "size-ver", "top_side", "bottom_side", "split_v", "2870a09082c103050810ffdffffe0204", "00008160000006810000408080010102"], (16.0, 16.0), |cr, _| turned(cr, FRAC_PI_2, double)),
    still(&["nwse-resize", "nw-resize", "se-resize", "size_fdiag", "size-fdiag", "top_left_corner", "bottom_right_corner", "c7088f0f3e6c8088236ef8e1e3e70000"], (16.0, 16.0), |cr, _| turned(cr, FRAC_PI_4, double)),
    still(&["nesw-resize", "ne-resize", "sw-resize", "size_bdiag", "size-bdiag", "top_right_corner", "bottom_left_corner", "fcf1c3c7cd4491d801f1e1c78f100000"], (16.0, 16.0), |cr, _| turned(cr, -FRAC_PI_4, double)),
    still(&["move", "all-scroll", "fleur", "size_all", "4498f0e0c1937ffe01fd06f973665830", "9081237383d90e509aa00f00170e968f"], (16.0, 16.0), |cr, _| four(cr)),
    still(&["not-allowed", "no-drop", "dnd-no-drop", "forbidden", "crossed_circle", "circle", "03b6e0fcb3499374a867c041f52298f0"], (16.0, 16.0), |cr, _| forbidden(cr)),
    still(&["help", "question_arrow", "whats_this", "left_ptr_help", "d9ce0ab605698f320427677b458ad60b", "5c6cd98b3f3ebcb1f9c7f1c204630408"], (1.0, 1.0), |cr, _| help(cr)),
    still(&["up-arrow", "center_ptr", "sb_up_arrow"], (16.0, 5.0), |cr, _| up(cr)),
    still(&["copy", "dnd-copy", "1081e37283d90000800003c07f3ef6bf", "6407b0e94181790501fd1e167b474872"], (1.0, 1.0), |cr, _| copy(cr)),
    still(&["alias", "link", "dnd-link", "3085a0e285430894940527032f8b26df", "640fb0e74195791501fd1ed57b41487f"], (1.0, 1.0), |cr, _| alias(cr)),
    still(&["grab", "openhand", "dnd-none", "dnd-ask"], (12.0, 12.0), |cr, _| palm(cr, 0.0)),
    still(&["grabbing", "closedhand", "dnd-move", "fcf21c00b30f7e3f83fe0dfd12e71cff"], (12.0, 12.0), |cr, _| palm(cr, 5.0)),
    still(&["zoom-in"], (12.0, 12.0), |cr, _| glass(cr, true)),
    still(&["zoom-out"], (12.0, 12.0), |cr, _| glass(cr, false)),
    Pointer { names: &["wait", "watch", "clock"], hotspot: (16.0, 16.0), animated: true, draw: |cr, at| ring(cr, (16.0, 16.0), 9.0, at) },
];

const PROGRESS: Pointer = Pointer {
    names: &["progress", "left_ptr_watch", "half-busy", "00000000000000020006000e7e9ffc3f", "08e8e1c95fe2fc01f976f1e063a24ccd", "3ecb610c1bf2410f44200f48c40d3599"],
    hotspot: (1.0, 1.0),
    animated: true,
    draw: |cr, at| {
        ring(cr, (21.5, 10.0), 5.5, at)?;
        arrow(cr)
    },
};

pub fn write(theme: &Path) -> Result<(), Failed> {
    let folder = theme.join("cursors");
    fs::create_dir_all(&folder)?;
    for pointer in POINTERS.iter().chain([&PROGRESS]) {
        fs::write(folder.join(pointer.names[0]), file(pointer)?)?;
        for name in &pointer.names[1..] {
            let link = folder.join(name);
            fs::remove_file(&link).ok();
            symlink(pointer.names[0], link)?;
        }
    }
    Ok(())
}

/// The file format of Xcursor: a table of contents, then every picture in every size.
fn file(pointer: &Pointer) -> Result<Vec<u8>, Failed> {
    const IMAGE: u32 = 0xfffd_0002;
    let frames = if pointer.animated { FRAMES } else { 1 };
    let count = SIZES.len() as u32 * frames;
    let mut head = Vec::from(*b"Xcur");
    let mut body = Vec::new();
    let put = |to: &mut Vec<u8>, numbers: &[u32]| numbers.iter().for_each(|n| to.extend(n.to_le_bytes()));
    put(&mut head, &[16, 0x1_0000, count]);
    let start = 16 + count * 12;
    for size in SIZES {
        for frame in 0..frames {
            put(&mut head, &[IMAGE, size, start + body.len() as u32]);
            let scale = f64::from(size) / f64::from(SIZES[0]);
            let side = (CANVAS * scale).ceil() as u32;
            let spot = |v: f64| ((v * scale) as u32).min(side - 1);
            let delay = if pointer.animated { FRAME_MILLIS } else { 0 };
            put(&mut body, &[36, IMAGE, size, 1, side, side, spot(pointer.hotspot.0), spot(pointer.hotspot.1), delay]);
            body.extend(picture(pointer.draw, side, scale, f64::from(frame) / f64::from(frames))?);
        }
    }
    head.extend(body);
    Ok(head)
}

fn picture(draw: Draw, side: u32, scale: f64, at: f64) -> Result<Vec<u8>, Failed> {
    let mut surface = ImageSurface::create(Format::ARgb32, side as i32, side as i32)?;
    {
        let cr = Context::new(&surface)?;
        cr.scale(scale, scale);
        cr.set_line_join(LineJoin::Miter);
        draw(&cr, at)?;
    }
    surface.flush();
    let pixels = surface.data()?;
    // Cairo keeps the numbers in the order of this computer.
    Ok(pixels.chunks_exact(4).flat_map(|p| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]).to_le_bytes()).collect())
}

type Drawn = Result<(), cairo::Error>;

fn black(cr: &Context) {
    cr.set_source_rgb(0.0, 0.0, 0.0);
}

fn white(cr: &Context) {
    cr.set_source_rgb(1.0, 1.0, 1.0);
}

fn shape(cr: &Context, points: &[(f64, f64)]) {
    points.iter().for_each(|(x, y)| cr.line_to(*x, *y));
    cr.close_path();
}

/// White inside, with a black line of one pixel around it.
fn outlined(cr: &Context) -> Drawn {
    black(cr);
    cr.set_line_width(2.0);
    cr.stroke_preserve()?;
    white(cr);
    cr.fill()
}

fn turned(cr: &Context, angle: f64, draw: fn(&Context) -> Drawn) -> Drawn {
    cr.save()?;
    cr.translate(16.0, 16.0);
    cr.rotate(angle);
    cr.translate(-16.0, -16.0);
    draw(cr)?;
    cr.restore()
}

fn arrow(cr: &Context) -> Drawn {
    shape(cr, &[(2.0, 2.4), (2.0, 17.1), (5.4, 13.8), (7.8, 19.4), (10.2, 18.4), (7.9, 12.9), (12.5, 12.9)]);
    cr.set_line_join(LineJoin::Round);
    outlined(cr)
}

/// Fingers are thick lines with round ends: first all of them in black, then all a little thinner in white.
fn fingers(cr: &Context, lines: &[(f64, f64, f64, f64)], palm: &[(f64, f64)]) -> Drawn {
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    for (width, color) in [(4.6, black as fn(&Context)), (2.6, white)] {
        color(cr);
        cr.set_line_width(width);
        for (x1, y1, x2, y2) in lines {
            cr.move_to(*x1, *y1);
            cr.line_to(*x2, *y2);
            cr.stroke()?;
        }
        shape(cr, palm);
        cr.set_line_width(width - 1.6);
        cr.stroke_preserve()?;
        cr.fill()?;
    }
    Ok(())
}

fn hand(cr: &Context) -> Drawn {
    let lines = [(8.0, 3.0, 8.0, 14.0), (11.4, 9.0, 11.4, 14.0), (14.8, 9.8, 14.8, 14.0), (18.1, 11.2, 18.1, 16.0), (3.6, 13.0, 7.0, 17.0)];
    fingers(cr, &lines, &[(7.4, 14.0), (18.7, 14.0), (18.7, 17.0), (16.6, 22.0), (9.0, 22.0), (5.8, 17.2)])?;
    creases(cr, &[9.7, 13.1, 16.5], 10.0, 14.5)
}

fn palm(cr: &Context, closed: f64) -> Drawn {
    let c = closed;
    let lines = [
        (8.0, 5.0 + c, 8.0, 14.0), (11.4, 3.6 + c * 1.2, 11.4, 14.0), (14.8, 4.4 + c * 1.1, 14.8, 14.0), (18.1, 6.4 + c * 0.8, 18.1, 15.0),
        (3.6 + c * 0.4, 12.4, 7.0, 16.5),
    ];
    fingers(cr, &lines, &[(7.4, 13.0), (18.7, 13.0), (18.7, 16.0), (16.6, 21.0), (9.0, 21.0), (5.8, 16.8)])?;
    creases(cr, &[9.7, 13.1, 16.5], 5.5 + c, 11.5 + c * 0.3)
}

/// The dark lines between fingers.
fn creases(cr: &Context, at: &[f64], top: f64, bottom: f64) -> Drawn {
    black(cr);
    cr.set_line_width(1.0);
    cr.set_line_cap(LineCap::Butt);
    for x in at {
        cr.move_to(*x, top);
        cr.line_to(*x, bottom);
    }
    cr.stroke()
}

fn beam(cr: &Context) -> Drawn {
    for (width, grow, color) in [(3.0, 1.0, white as fn(&Context)), (1.0, 0.0, black)] {
        color(cr);
        cr.set_line_width(width);
        cr.move_to(16.5, 7.5);
        cr.line_to(16.5, 24.5);
        for y in [7.5, 24.5] {
            cr.move_to(13.0 - grow, y);
            cr.line_to(16.0, y);
            cr.move_to(17.0, y);
            cr.line_to(20.0 + grow, y);
        }
        cr.stroke()?;
    }
    Ok(())
}

fn cross(cr: &Context) -> Drawn {
    for (width, grow, color) in [(3.0, 1.0, white as fn(&Context)), (1.0, 0.0, black)] {
        color(cr);
        cr.set_line_width(width);
        cr.move_to(16.5, 6.0 - grow);
        cr.line_to(16.5, 27.0 + grow);
        cr.move_to(6.0 - grow, 16.5);
        cr.line_to(27.0 + grow, 16.5);
        cr.stroke()?;
    }
    Ok(())
}

fn double(cr: &Context) -> Drawn {
    let half = [(5.5, 16.0), (10.0, 11.5), (10.0, 15.0), (22.0, 15.0), (22.0, 11.5), (26.5, 16.0)];
    let back = half.iter().rev().filter(|p| p.1 != 16.0).map(|(x, y)| (*x, 32.0 - y));
    let all: Vec<_> = half.iter().copied().chain(back).collect();
    shape(cr, &all);
    outlined(cr)
}

fn four(cr: &Context) -> Drawn {
    let arm = [(17.0, 15.0), (22.5, 15.0), (22.5, 12.0), (26.5, 16.0), (22.5, 20.0), (22.5, 17.0)];
    let turn = |(x, y): (f64, f64), times: i32| (0..times).fold((x - 16.0, y - 16.0), |(x, y), _| (-y, x));
    let all: Vec<_> = (0..4).flat_map(|times| arm.map(|p| turn(p, times))).map(|(x, y)| (x + 16.0, y + 16.0)).collect();
    shape(cr, &all);
    outlined(cr)
}

fn forbidden(cr: &Context) -> Drawn {
    for (width, color) in [(4.5, black as fn(&Context)), (2.5, white)] {
        color(cr);
        cr.set_line_width(width);
        cr.arc(16.0, 16.0, 7.5, 0.0, TAU);
        cr.stroke()?;
        let part = 7.5 * FRAC_PI_4.cos();
        cr.move_to(16.0 - part, 16.0 - part);
        cr.line_to(16.0 + part, 16.0 + part);
        cr.stroke()?;
    }
    Ok(())
}

fn help(cr: &Context) -> Drawn {
    cr.set_line_cap(LineCap::Round);
    for (width, color) in [(4.2, black as fn(&Context)), (2.2, white)] {
        color(cr);
        cr.set_line_width(width);
        cr.arc(20.0, 7.0, 3.4, PI, TAU + 0.5);
        cr.line_to(20.0, 11.0);
        cr.line_to(20.0, 12.6);
        cr.stroke()?;
        cr.move_to(20.0, 16.6);
        cr.line_to(20.0, 16.7);
        cr.stroke()?;
    }
    arrow(cr)
}

fn up(cr: &Context) -> Drawn {
    shape(cr, &[(16.0, 6.0), (21.0, 11.5), (17.0, 11.5), (17.0, 25.0), (15.0, 25.0), (15.0, 11.5), (11.0, 11.5)]);
    outlined(cr)
}

/// A small sheet at the arrow, for the sign of what dropping would do.
fn sheet(cr: &Context) -> Drawn {
    white(cr);
    cr.rectangle(13.5, 16.5, 12.0, 12.0);
    cr.fill_preserve()?;
    black(cr);
    cr.set_line_width(1.0);
    cr.stroke()?;
    arrow(cr)
}

fn copy(cr: &Context) -> Drawn {
    sheet(cr)?;
    black(cr);
    cr.set_line_width(1.0);
    cr.move_to(19.5, 19.0);
    cr.line_to(19.5, 26.0);
    cr.move_to(16.0, 22.5);
    cr.line_to(23.0, 22.5);
    cr.stroke()
}

fn alias(cr: &Context) -> Drawn {
    sheet(cr)?;
    black(cr);
    cr.set_line_width(1.3);
    cr.move_to(16.0, 26.0);
    cr.curve_to(16.0, 23.0, 18.0, 21.7, 21.0, 21.7);
    cr.stroke()?;
    shape(cr, &[(20.0, 19.2), (23.0, 21.7), (20.0, 24.2)]);
    cr.fill()
}

fn glass(cr: &Context, larger: bool) -> Drawn {
    cr.set_line_cap(LineCap::Round);
    for (width, color) in [(5.0, black as fn(&Context)), (3.0, white)] {
        color(cr);
        cr.set_line_width(width);
        cr.move_to(17.5, 17.5);
        cr.line_to(23.5, 23.5);
        cr.stroke()?;
    }
    cr.arc(12.0, 12.0, 7.0, 0.0, TAU);
    white(cr);
    cr.fill_preserve()?;
    black(cr);
    cr.set_line_width(1.4);
    cr.stroke()?;
    cr.move_to(9.0, 12.0);
    cr.line_to(15.0, 12.0);
    if larger {
        cr.move_to(12.0, 9.0);
        cr.line_to(12.0, 15.0);
    }
    cr.stroke()
}

/// The blue ring of waiting, of which a brighter part runs around; `at` is from 0 to 1.
fn ring(cr: &Context, (x, y): (f64, f64), radius: f64, at: f64) -> Drawn {
    let width = radius * 0.42;
    cr.set_line_cap(LineCap::Butt);
    cr.arc(x, y, radius, 0.0, TAU);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(width + 1.6);
    cr.stroke_preserve()?;
    cr.set_source_rgb(0.0, 0.36, 0.72);
    cr.set_line_width(width);
    cr.stroke()?;
    cr.set_source_rgb(0.42, 0.82, 1.0);
    cr.set_line_cap(LineCap::Round);
    let start = at * TAU - FRAC_PI_2;
    cr.arc(x, y, radius, start, start + TAU * 0.3);
    cr.set_line_width(width * 0.8);
    cr.stroke()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_used_once() {
        let mut names: Vec<_> = POINTERS.iter().chain([&PROGRESS]).flat_map(|p| p.names).collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all);
    }

    #[test]
    fn the_file_holds_what_its_head_says() {
        for pointer in [&POINTERS[0], &PROGRESS] {
            let file = file(pointer).unwrap();
            let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
            let count = number(12);
            assert_eq!(count, SIZES.len() * if pointer.animated { FRAMES as usize } else { 1 });
            let last = number(16 + (count - 1) * 12 + 8);
            assert_eq!(last + 36 + number(last + 16) * number(last + 20) * 4, file.len());
        }
    }
}
