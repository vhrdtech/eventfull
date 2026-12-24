//! SVG 1.1 from the shapes.
//!
//! Written by hand: the elements are few, and each text and name goes through [Xml], for a track's name is outside data.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt::{self, Display, Formatter};
use std::io::Write;
use std::path::Path;

use egui::{Pos2, Rect};
use eventfull_export_host::{ExportError, Pace, Progress, to_file};

use crate::png::{go_on, write_png};
use crate::shapes::{Drawing, Item, Line, Mark, Paint, Step, TextRun};
use crate::{PictureFact, Pixels};

/// The elements written between two questions whether to go on.
const PACE_ITEMS: usize = 1_024;

/// The bytes turned into base64 at once: a multiple of 3, so only the last group is filled up.
const BASE64_BYTES: usize = 3 * 1_024;

/// Writes `drawing` as an SVG at `path`, on a thread that may wait. The file appears once it is whole.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it; else what failed.
pub fn save_svg(
    path: &Path,
    drawing: &Drawing,
    pixels: Option<&Pixels>,
    (title, facts): (&str, &[PictureFact]),
    pace: Pace<'_>,
) -> Result<(), ExportError> {
    to_file(path, pace, |mut out| {
        write_svg(&mut out, drawing, pixels, (title, facts), pace)?;
        Ok(out.flush()?)
    })
}

/// Writes `drawing` as an SVG named `title`, with `facts` as its description. `pixels` are the rendered shapes of
/// [Drawing::take_raster], at the size of the drawing.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it, [MissingPixels] as the source when shapes were not rendered; else
/// what failed.
pub fn write_svg(
    mut out: impl Write,
    drawing: &Drawing,
    pixels: Option<&Pixels>,
    (title, facts): (&str, &[PictureFact]),
    pace: Pace<'_>,
) -> Result<(), ExportError> {
    if drawing.needs_pixels() && pixels.is_none_or(|pixels| pixels.size() != drawing.size.pixels()) {
        return Err(ExportError::Write(std::io::Error::other(MissingPixels)));
    }
    let size = drawing.size.points();
    let (width, height) = (Num(size.x), Num(size.y));
    writeln!(out, r#"<?xml version="1.0" encoding="UTF-8"?>"#)?;
    writeln!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" version="1.1" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
    )?;
    writeln!(out, "<title>{}</title>", Xml(title))?;
    if !facts.is_empty() {
        let lines: Vec<String> = facts.iter().map(|fact| format!("{}: {}", fact.name, fact.value)).collect();
        writeln!(out, "<desc>{}</desc>", Xml(&lines.join("\n")))?;
    }
    let clips = clips(&mut out, &drawing.items)?;
    if let Some(ground) = drawing.ground {
        writeln!(out, r#"<rect width="{width}" height="{height}"{}/>"#, Fill(Some(ground)))?;
    }
    let total = drawing.items.len() as u64;
    let mut open: Option<usize> = None;
    for (at, item) in drawing.items.iter().enumerate() {
        if at % PACE_ITEMS == 0 {
            go_on(pace, at as u64, total)?;
        }
        let clip = item.clip.and_then(|clip| clips.get(&key(clip)).copied());
        if clip != open {
            if open.is_some() {
                writeln!(out, "</g>")?;
            }
            if let Some(clip) = clip {
                writeln!(out, r##"<g clip-path="url(#c{clip})">"##)?;
            }
            open = clip;
        }
        if let Mark::Picture(region) = item.mark {
            image(&mut out, drawing, region, pixels, pace)?;
        } else {
            element(&mut out, item)?;
        }
    }
    if open.is_some() {
        writeln!(out, "</g>")?;
    }
    writeln!(out, "</svg>")?;
    Ok(())
}

/// The shapes that must be rendered were not given, or in another size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingPixels;

impl Display for MissingPixels {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("the rendered parts of the picture are missing")
    }
}

impl std::error::Error for MissingPixels {}

/// A rectangle as a key: equal ones have equal bits.
fn key(rect: Rect) -> [u32; 4] {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::to_bits)
}

/// Writes every clip once (SVG 1.1, section 14.3.5) and gives their numbers.
fn clips(out: &mut impl Write, items: &[Item]) -> std::io::Result<BTreeMap<[u32; 4], usize>> {
    let mut clips = BTreeMap::new();
    for clip in items.iter().filter_map(|item| item.clip) {
        let next = clips.len();
        let Entry::Vacant(place) = clips.entry(key(clip)) else { continue };
        if next == 0 {
            writeln!(out, "<defs>")?;
        }
        writeln!(out, r#"<clipPath id="c{next}"><rect{}/></clipPath>"#, Place(clip))?;
        place.insert(next);
    }
    if !clips.is_empty() {
        writeln!(out, "</defs>")?;
    }
    Ok(clips)
}

/// Writes one element (sections 8, 9 and 10).
fn element(out: &mut impl Write, item: &Item) -> std::io::Result<()> {
    let turn = Turned(item);
    match &item.mark {
        Mark::Line { points: [from, to], line } => writeln!(
            out,
            r#"<line x1="{}" y1="{}" x2="{}" y2="{}"{}{turn}/>"#,
            Num(from.x),
            Num(from.y),
            Num(to.x),
            Num(to.y),
            Stroked(Some(*line))
        ),
        Mark::Path { steps, fill, line } => writeln!(out, r#"<path d="{}"{}{}{turn}/>"#, Steps(steps), Fill(*fill), Stroked(*line)),
        Mark::Rect { rect, radius, fill, line } => {
            write!(out, "<rect{}", Place(*rect))?;
            if *radius > 0.0 {
                write!(out, r#" rx="{}""#, Num(*radius))?;
            }
            writeln!(out, "{}{}{turn}/>", Fill(*fill), Stroked(*line))
        }
        Mark::Ellipse { center, radius, fill, line } => {
            let (x, y) = (Num(center.x), Num(center.y));
            if radius.x == radius.y {
                write!(out, r#"<circle cx="{x}" cy="{y}" r="{}""#, Num(radius.x))?;
            } else {
                write!(out, r#"<ellipse cx="{x}" cy="{y}" rx="{}" ry="{}""#, Num(radius.x), Num(radius.y))?;
            }
            writeln!(out, "{}{}{turn}/>", Fill(*fill), Stroked(*line))
        }
        Mark::Text(run) => text(out, run, &turn),
        // Written by the caller, which has the pixels.
        Mark::Picture(_) => Ok(()),
    }
}

/// Writes a run of text (section 10.4). `textLength` keeps its place where another font stands in.
fn text(out: &mut impl Write, run: &TextRun, turn: &Turned<'_>) -> std::io::Result<()> {
    let (x, y, size) = (Num(run.at.x), Num(run.at.y), Num(run.size));
    write!(out, r#"<text x="{x}" y="{y}" font-family="{}" font-size="{size}""#, Xml(&run.family))?;
    if run.text.chars().nth(1).is_some() && run.width > 0.0 {
        write!(out, r#" textLength="{}""#, Num(run.width))?;
    }
    if run.italics {
        write!(out, r#" font-style="italic""#)?;
    }
    match (run.underline, run.strikethrough) {
        (true, true) => write!(out, r#" text-decoration="underline line-through""#)?,
        (true, false) => write!(out, r#" text-decoration="underline""#)?,
        (false, true) => write!(out, r#" text-decoration="line-through""#)?,
        (false, false) => {}
    }
    writeln!(out, r#" xml:space="preserve"{}{turn}>{}</text>"#, Fill(Some(run.paint)), Xml(&run.text))
}

/// Embeds the part of `pixels` at `region` as a PNG (section 5.7); a region that was joined to another has none.
fn image(out: &mut impl Write, drawing: &Drawing, region: usize, pixels: Option<&Pixels>, pace: Pace<'_>) -> Result<(), ExportError> {
    let (Some(rect), Some(pixels)) = (drawing.regions.get(region).copied().flatten(), pixels) else {
        return Ok(());
    };
    let scale = drawing.size.scale();
    // The region lies on whole pixels; the rounding only takes back the division by the scale.
    let [left, top, right, bottom] = [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|side| (side * scale).round() as u32);
    let Some(part) = pixels.part([left, top], [right.saturating_sub(left), bottom.saturating_sub(top)]) else {
        return Ok(());
    };
    let mut png = Vec::new();
    // Its rows are no part of the progress told, but a stop holds here too.
    let quiet = |_: Progress| pace(Progress { rows: 0, total: None, end_permille: None });
    write_png(&mut png, &part, scale, &[], &quiet)?;
    write!(out, r#"<image{} preserveAspectRatio="none" xlink:href="data:image/png;base64,"#, Place(rect))?;
    base64(out, &png)?;
    writeln!(out, r#""/>"#)?;
    Ok(())
}

/// Writes `bytes` in base64 (RFC 4648, section 4).
fn base64(out: &mut impl Write, bytes: &[u8]) -> std::io::Result<()> {
    let mut text = Vec::with_capacity(BASE64_BYTES / 3 * 4);
    for part in bytes.chunks(BASE64_BYTES) {
        text.clear();
        for group in part.chunks(3) {
            let (a, b, c) = match group {
                [a, b, c] => (*a, Some(*b), Some(*c)),
                [a, b] => (*a, Some(*b), None),
                [a] => (*a, None, None),
                _ => continue,
            };
            let bits = u32::from_be_bytes([0, a, b.unwrap_or(0), c.unwrap_or(0)]);
            text.push(digit(bits >> 18));
            text.push(digit(bits >> 12));
            text.push(if b.is_some() { digit(bits >> 6) } else { b'=' });
            text.push(if c.is_some() { digit(bits) } else { b'=' });
        }
        out.write_all(&text)?;
    }
    Ok(())
}

/// The base64 digit of the lowest six bits.
fn digit(bits: u32) -> u8 {
    let value = (bits & 63) as u8;
    match value {
        0..=25 => b'A' + value,
        26..=51 => b'a' + (value - 26),
        52..=61 => b'0' + (value - 52),
        62 => b'+',
        _ => b'/',
    }
}

/// Text as XML holds it: its own signs escaped, and U+FFFD for what XML 1.0 has no place for (section 2.2).
struct Xml<'a>(&'a str);

impl Display for Xml<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        use fmt::Write as _;
        for c in self.0.chars() {
            match c {
                '&' => f.write_str("&amp;")?,
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '"' => f.write_str("&quot;")?,
                '\'' => f.write_str("&apos;")?,
                // As it stands, a parser would turn it into a line end.
                '\r' => f.write_str("&#13;")?,
                '\t' | '\n' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}' => f.write_char(c)?,
                _ => f.write_char('\u{fffd}')?,
            }
        }
        Ok(())
    }
}

/// A number with at most three decimals: a thousandth of a point is not seen.
struct Num(f32);

impl Display for Num {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let value = if self.0.is_finite() { f64::from(self.0) } else { 0.0 };
        // Adding zero turns -0 into 0.
        write!(f, "{}", (value * 1_000.0).round() / 1_000.0 + 0.0)
    }
}

/// The place of a rectangle.
struct Place(Rect);

impl Display for Place {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Rect { min, .. } = self.0;
        // A negative side is an error in SVG.
        let (width, height) = (self.0.width().max(0.0), self.0.height().max(0.0));
        write!(f, r#" x="{}" y="{}" width="{}" height="{}""#, Num(min.x), Num(min.y), Num(width), Num(height))
    }
}

/// The attributes of a fill; without one, SVG would fill with black.
struct Fill(Option<Paint>);

impl Display for Fill {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(paint) => painted(f, "fill", paint),
            None => f.write_str(r#" fill="none""#),
        }
    }
}

/// The attributes of a stroke.
struct Stroked(Option<Line>);

impl Display for Stroked {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Some(line) = self.0 else { return Ok(()) };
        painted(f, "stroke", line.paint)?;
        write!(f, r#" stroke-width="{}""#, Num(line.width))
    }
}

fn painted(f: &mut Formatter<'_>, name: &str, paint: Paint) -> fmt::Result {
    let [r, g, b] = paint.rgb;
    write!(f, r##" {name}="#{r:02x}{g:02x}{b:02x}""##)?;
    if paint.alpha < 1.0 {
        write!(f, r#" {name}-opacity="{}""#, Num(paint.alpha))?;
    }
    Ok(())
}

/// The turn of an element (section 7.6); degrees, clockwise.
struct Turned<'a>(&'a Item);

impl Display for Turned<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Some(turn) = self.0.turn else { return Ok(()) };
        let Pos2 { x, y } = turn.center;
        write!(f, r#" transform="rotate({} {} {})""#, Num(turn.radians.to_degrees()), Num(x), Num(y))
    }
}

/// The steps of a path (section 8.3).
struct Steps<'a>(&'a [Step]);

impl Display for Steps<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for step in self.0 {
            match *step {
                Step::Move(to) => write!(f, "M{}", At(to))?,
                Step::Line(to) => write!(f, "L{}", At(to))?,
                Step::Quadratic(by, to) => write!(f, "Q{} {}", At(by), At(to))?,
                Step::Cubic(by, and, to) => write!(f, "C{} {} {}", At(by), At(and), At(to))?,
                Step::Corner { radius, to } => write!(f, "A{0} {0} 0 0 1 {1}", Num(radius), At(to))?,
                Step::Close => f.write_str("Z")?,
            }
        }
        Ok(())
    }
}

/// A point of a path.
struct At(Pos2);

impl Display for At {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", Num(self.0.x), Num(self.0.y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_that_of_the_rfc() {
        // RFC 4648, section 10
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("foobar", "Zm9vYmFy"),
        ] {
            let mut out = Vec::new();
            base64(&mut out, plain.as_bytes()).expect("a Vec takes every write");
            assert_eq!(String::from_utf8_lossy(&out), coded, "{plain:?}");
        }
        let mut out = Vec::new();
        base64(&mut out, &[0xfb, 0xff, 0xfe]).expect("a Vec takes every write");
        assert_eq!(String::from_utf8_lossy(&out), "+//+", "the last two digits");
    }

    #[test]
    fn numbers_are_short_and_always_numbers() {
        for (value, text) in [
            (1.0, "1"),
            (0.12345, "0.123"),
            (-0.0001, "0"),
            (1e7, "10000000"),
            (f32::NAN, "0"),
            (f32::INFINITY, "0"),
        ] {
            assert_eq!(Num(value).to_string(), text);
        }
    }

    #[test]
    fn text_never_leaves_its_place() {
        assert_eq!(Xml(r#"<b>&"'"#).to_string(), "&lt;b&gt;&amp;&quot;&apos;");
        assert_eq!(
            Xml("a\0b\u{1b}\u{ffff}\r").to_string(),
            "a\u{fffd}b\u{fffd}\u{fffd}&#13;",
            "XML has no place for a control character"
        );
    }
}
