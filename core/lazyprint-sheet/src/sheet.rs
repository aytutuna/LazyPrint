use std::collections::HashMap;

use lazy_pdf_filters::encode::flate;
use lazy_pdf_syntax::Document;
use lazy_pdf_write::import::{Copier, Form, geometry, import_page};
use lazy_pdf_write::{Collector, num};
use lazyprint_layout::{
    CUT_MARK_LENGTH, LayoutRect, LayoutSize, Placement, PrintableArea, SheetSide,
};

use crate::Matrix;

const BORDER_WIDTH: f64 = 0.5;
const MARK_RADIUS: f64 = 0.5;
const MARK_INSET: f64 = 8.0;
/// Where Helvetica's baseline lies below the top of its line box, in em.
const ASCENT: f64 = 0.77;
const CIRCLE: f64 = 0.5523;
/// The most a picture is drawn at, in pixels per inch.
pub const MAX_DPI: f64 = 600.0;

/// A color in 0 to 255 per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl TestColor {
    pub const BLACK: TestColor = TestColor { r: 0, g: 0, b: 0 };

    /// A gray: 0 is black, 255 white.
    pub fn gray(level: u8) -> TestColor {
        TestColor {
            r: level,
            g: level,
            b: level,
        }
    }

    fn components(self) -> String {
        format!(
            "{} {} {}",
            num(self.r as f64 / 255.0),
            num(self.g as f64 / 255.0),
            num(self.b as f64 / 255.0)
        )
    }
}

/// One thing a test page draws, in points on the sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum TestPageItem {
    /// A filled rectangle.
    Rect { bounds: LayoutRect, fill: TestColor },
    /// A straight line of the given width.
    Line {
        from: (f64, f64),
        to: (f64, f64),
        width: f64,
        color: TestColor,
    },
    /// A line of text; `at` is the top-left corner of its line box.
    Text {
        value: String,
        at: (f64, f64),
        size: f64,
        bold: bool,
    },
    /// An arrow filling `bounds`, pointing up or down.
    Arrow { bounds: LayoutRect, up: bool },
}

/// A picture of a page, RGB with an optional alpha channel, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
    pub alpha: Option<Vec<u8>>,
}

/// Draws a page as pixels, for documents that are not PDFs and for PDF pages that cannot be taken over.
pub trait PageRenderer {
    fn render(
        &mut self,
        document: usize,
        index: usize,
        crop: Option<LayoutRect>,
        width: usize,
        height: usize,
    ) -> Option<Picture>;
}

/// One document of the job: an opened PDF (a document that is not one has none), and the quarter turns the user gave each
/// of its pages.
pub struct DocumentSource {
    pub pdf: Option<Document>,
    pub user_turns: Vec<u8>,
}

impl DocumentSource {
    fn turns_of(&self, index: usize) -> u8 {
        self.user_turns.get(index).copied().unwrap_or(0) & 3
    }
}

/// A crop given on the page after the user's `turns`, as it lies on `page`, the page before them.
pub fn unturn(crop: LayoutRect, page: LayoutSize, turns: u8) -> LayoutRect {
    let LayoutRect {
        x,
        y,
        width,
        height,
    } = crop;
    match turns & 3 {
        1 => LayoutRect {
            x: y,
            y: page.height - x - width,
            width: height,
            height: width,
        },
        2 => LayoutRect {
            x: page.width - x - width,
            y: page.height - y - height,
            width,
            height,
        },
        3 => LayoutRect {
            x: page.width - y - height,
            y: x,
            width: height,
            height: width,
        },
        _ => crop,
    }
}

/// A head over a stem, filling the bounds; pointing down when it is not `up`.
pub fn arrow_shape(b: LayoutRect, up: bool) -> Vec<(f64, f64)> {
    let head = b.height * 0.45;
    let stem = b.width * 0.4;
    let centre = b.x + b.width / 2.0;
    let points = [
        (centre, b.y),
        (b.x + b.width, b.y + head),
        (centre + stem / 2.0, b.y + head),
        (centre + stem / 2.0, b.y + b.height),
        (centre - stem / 2.0, b.y + b.height),
        (centre - stem / 2.0, b.y + head),
        (b.x, b.y + head),
    ];
    if up {
        points.to_vec()
    } else {
        points
            .iter()
            .map(|&(x, y)| (x, 2.0 * b.y + b.height - y))
            .collect()
    }
}

type FormKey = (usize, usize, Option<[u64; 4]>);

/// What one page's resources hold: forms, images and fonts, by the names its content uses.
#[derive(Default)]
struct PageResources {
    forms: Vec<(String, usize)>,
    images: Vec<(String, usize)>,
    fonts: [bool; 2],
}

pub struct SheetWriter<R: PageRenderer> {
    documents: Vec<DocumentSource>,
    renderer: R,
    out: Collector,
    copiers: HashMap<usize, Copier>,
    forms: HashMap<FormKey, Option<Form>>,
    fonts: [usize; 2],
    pages: Vec<usize>,
}

impl<R: PageRenderer> SheetWriter<R> {
    pub fn new(documents: Vec<DocumentSource>, renderer: R) -> SheetWriter<R> {
        let mut out = Collector::new();
        out.alloc(); // 1: the catalog
        out.alloc(); // 2: the page tree
        SheetWriter {
            documents,
            renderer,
            out,
            copiers: HashMap::new(),
            forms: HashMap::new(),
            fonts: [0, 0],
            pages: Vec::new(),
        }
    }

    /// Adds a page the size of the paper with the side drawn on it; `dpi` is the resolution of its pictures. `items` are
    /// a test page's, `marked` adds the dot that shows which side of a sheet is the blank back, and `turned` draws the
    /// side half a turn about the middle of the paper.
    pub fn add_side(
        &mut self,
        side: &SheetSide,
        area: PrintableArea,
        dpi: f64,
        items: &[TestPageItem],
        marked: bool,
        turned: bool,
    ) {
        let dpi = dpi.min(MAX_DPI);
        let paper = area.paper;
        let mut content = String::new();
        let mut resources = PageResources::default();
        for placement in &side.placements {
            self.place(&mut content, &mut resources, placement, paper, dpi);
        }
        self.mark(
            &mut content,
            &mut resources,
            side,
            area,
            items,
            marked,
            turned,
        );

        let contents = self.out.alloc();
        self.out.set_stream(
            contents,
            "/Filter /FlateDecode",
            flate(content.as_bytes(), 6),
        );
        let page = self.out.alloc();
        let mut dict = format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources <<",
            num(paper.width),
            num(paper.height)
        );
        if !resources.forms.is_empty() || !resources.images.is_empty() {
            dict.push_str("/XObject <<");
            for (name, number) in resources.forms.iter().chain(&resources.images) {
                dict.push_str(&format!("/{name} {number} 0 R"));
            }
            dict.push_str(">>");
        }
        if resources.fonts.iter().any(|&used| used) {
            dict.push_str("/Font <<");
            for (i, used) in resources.fonts.iter().enumerate() {
                if *used {
                    dict.push_str(&format!("/F{i} {} 0 R", self.fonts[i]));
                }
            }
            dict.push_str(">>");
        }
        dict.push_str(&format!(">> /Contents {contents} 0 R>>"));
        self.out.set(page, dict);
        self.pages.push(page);
    }

    /// The PDF with every side added so far.
    pub fn save(mut self) -> Vec<u8> {
        self.out.set(1, "<</Type /Catalog /Pages 2 0 R>>");
        let kids: Vec<String> = self.pages.iter().map(|p| format!("{p} 0 R")).collect();
        self.out.set(
            2,
            format!(
                "<</Type /Pages /Kids [{}] /Count {}>>",
                kids.join(" "),
                self.pages.len()
            ),
        );
        self.out.finish("1.7", "/Root 1 0 R")
    }

    fn place(
        &mut self,
        content: &mut String,
        resources: &mut PageResources,
        placement: &Placement,
        paper: LayoutSize,
        dpi: f64,
    ) {
        let document = placement.page.document;
        if document >= self.documents.len() {
            return;
        }
        let frame = placement.frame;
        let sideways = placement.turns % 2 == 1;
        // The page as it lies before turning: the frame's shape, turned back.
        let (width, height) = if sideways {
            (frame.height, frame.width)
        } else {
            (frame.width, frame.height)
        };
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        // From the box of width by height with its top-left at the origin onto the paper, in PDF space.
        let onto = Matrix::translate(-width / 2.0, -height / 2.0)
            .then(Matrix::quarter_turns(placement.turns))
            .then(Matrix::translate(
                frame.x + frame.width / 2.0,
                frame.y + frame.height / 2.0,
            ))
            .then(Matrix([1.0, 0.0, 0.0, -1.0, 0.0, paper.height]));
        if self.place_pdf(content, resources, placement, width, height, onto) {
            return;
        }
        self.place_picture(content, resources, placement, width, height, dpi, onto);
    }

    /// The page as a form; false when it cannot be made.
    fn place_pdf(
        &mut self,
        content: &mut String,
        resources: &mut PageResources,
        placement: &Placement,
        width: f64,
        height: f64,
        onto: Matrix,
    ) -> bool {
        let document = placement.page.document;
        let index = placement.page.index;
        let user = self.documents[document].turns_of(index);
        let Some(pdf) = self.documents[document].pdf.as_mut() else {
            return false;
        };
        let pages = pdf.pages();
        let Some(page) = pages.get(index) else {
            return false;
        };
        let geo = geometry(pdf, page);
        // The crop is on the page after the user's turns, the form on the page before them.
        let part = match placement.crop {
            Some(crop) => unturn(
                crop,
                LayoutSize {
                    width: geo.shown_width,
                    height: geo.shown_height,
                },
                user,
            ),
            None => LayoutRect {
                x: 0.0,
                y: 0.0,
                width: geo.shown_width,
                height: geo.shown_height,
            },
        };
        if part.width <= 0.0 || part.height <= 0.0 {
            return false;
        }

        // The form's space is y up from the bottom-left of the part, as shown: turned by the user's turns about the
        // origin, then back into the positive quadrant, and stretched to the frame's shape.
        let (turned_width, turned_height) = if user % 2 == 1 {
            (part.height, part.width)
        } else {
            (part.width, part.height)
        };
        let matrix = Matrix([1.0, 0.0, 0.0, -1.0, 0.0, part.height])
            .then(Matrix::quarter_turns(user))
            .then(Matrix::translate(
                match user {
                    1 => part.height,
                    2 => part.width,
                    _ => 0.0,
                },
                match user {
                    2 => part.height,
                    3 => part.width,
                    _ => 0.0,
                },
            ))
            .then(Matrix::scale(width / turned_width, height / turned_height))
            .then(onto);

        let key: FormKey = (
            document,
            index,
            placement
                .crop
                .map(|c| [c.x, c.y, c.width, c.height].map(f64::to_bits)),
        );
        let form = match self.forms.get(&key) {
            Some(known) => *known,
            None => {
                let copier = self.copiers.entry(document).or_default();
                let made = import_page(
                    pdf,
                    copier,
                    index,
                    Some((part.x, part.y, part.width, part.height)),
                    &mut self.out,
                )
                .ok();
                self.forms.insert(key, made);
                made
            }
        };
        let Some(form) = form else {
            return false;
        };
        let name = match resources.forms.iter().find(|(_, n)| *n == form.object) {
            Some((name, _)) => name.clone(),
            None => {
                let name = format!("Fm{}", resources.forms.len());
                resources.forms.push((name.clone(), form.object));
                name
            }
        };
        content.push_str(&format!("q {} cm /{name} Do Q\n", matrix_text(matrix)));
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn place_picture(
        &mut self,
        content: &mut String,
        resources: &mut PageResources,
        placement: &Placement,
        width: f64,
        height: f64,
        dpi: f64,
        onto: Matrix,
    ) {
        let pixels = |points: f64| ((points * dpi / 72.0).round_ties_even() as usize).max(1);
        let Some(picture) = self.renderer.render(
            placement.page.document,
            placement.page.index,
            placement.crop,
            pixels(width),
            pixels(height),
        ) else {
            return;
        };
        let object = lazy_pdf_write::image::add_rgb_image(
            &mut self.out,
            picture.width,
            picture.height,
            &picture.rgb,
            picture.alpha.as_deref(),
        );
        let name = format!("Im{}", resources.images.len());
        resources.images.push((name.clone(), object));
        // An image is the unit square with its top row at y = 1.
        let matrix = Matrix([width, 0.0, 0.0, -height, 0.0, height]).then(onto);
        content.push_str(&format!("q {} cm /{name} Do Q\n", matrix_text(matrix)));
    }

    #[allow(clippy::too_many_arguments)]
    fn mark(
        &mut self,
        content: &mut String,
        resources: &mut PageResources,
        side: &SheetSide,
        area: PrintableArea,
        items: &[TestPageItem],
        marked: bool,
        turned: bool,
    ) {
        let paper = area.paper;
        let printable = area.printable();
        // A turned side (the back of the two-sided check) is drawn half a turn about the middle of the paper.
        let pdf = |x: f64, y: f64| {
            if turned {
                (paper.width - x, y)
            } else {
                (x, paper.height - y)
            }
        };
        // Like the pixels, the borders are not turned with the rest of a turned side.
        let up = |x: f64, y: f64| (x, paper.height - y);

        let gray = TestColor::gray(128);
        if side.borders {
            for placement in &side.placements {
                let f = placement.frame;
                path(
                    content,
                    &[
                        up(f.x, f.y),
                        up(f.x + f.width, f.y),
                        up(f.x + f.width, f.y + f.height),
                        up(f.x, f.y + f.height),
                    ],
                    true,
                    None,
                    Some((gray, BORDER_WIDTH)),
                );
            }
        }
        for f in &side.cut_cells {
            for (x, dx) in [(f.x, -1.0), (f.x + f.width, 1.0)] {
                for (y, dy) in [(f.y, -1.0), (f.y + f.height, 1.0)] {
                    path(
                        content,
                        &[up(x, y), up(x + dx * CUT_MARK_LENGTH, y)],
                        false,
                        None,
                        Some((gray, 0.5)),
                    );
                    path(
                        content,
                        &[up(x, y), up(x, y + dy * CUT_MARK_LENGTH)],
                        false,
                        None,
                        Some((gray, 0.5)),
                    );
                }
            }
        }
        for item in items {
            match item {
                TestPageItem::Rect { bounds: b, fill } => path(
                    content,
                    &[
                        pdf(b.x, b.y),
                        pdf(b.x + b.width, b.y),
                        pdf(b.x + b.width, b.y + b.height),
                        pdf(b.x, b.y + b.height),
                    ],
                    true,
                    Some(*fill),
                    None,
                ),
                TestPageItem::Line {
                    from,
                    to,
                    width,
                    color,
                } => path(
                    content,
                    &[pdf(from.0, from.1), pdf(to.0, to.1)],
                    false,
                    None,
                    Some((*color, *width)),
                ),
                TestPageItem::Text {
                    value,
                    at,
                    size,
                    bold,
                } => self.text(content, resources, value, *at, *size, *bold, paper, turned),
                TestPageItem::Arrow {
                    bounds,
                    up: points_up,
                } => {
                    let points: Vec<(f64, f64)> = arrow_shape(*bounds, *points_up)
                        .into_iter()
                        .map(|(x, y)| pdf(x, y))
                        .collect();
                    path(content, &points, true, Some(TestColor::BLACK), None);
                }
            }
        }
        if marked {
            dot(
                content,
                (
                    printable.x + MARK_INSET,
                    paper.height - printable.y - MARK_INSET,
                ),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        content: &mut String,
        resources: &mut PageResources,
        value: &str,
        at: (f64, f64),
        size: f64,
        bold: bool,
        paper: LayoutSize,
        turned: bool,
    ) {
        let slot = bold as usize;
        if self.fonts[slot] == 0 {
            let number = self.out.alloc();
            let name = if bold { "Helvetica-Bold" } else { "Helvetica" };
            self.out.set(
                number,
                format!(
                    "<</Type /Font /Subtype /Type1 /BaseFont /{name} /Encoding /WinAnsiEncoding>>"
                ),
            );
            self.fonts[slot] = number;
        }
        resources.fonts[slot] = true;
        // `at` is the top of the line box and text sits on its baseline.
        let baseline = at.1 + size * ASCENT;
        let m = Matrix([
            if turned { -1.0 } else { 1.0 },
            0.0,
            0.0,
            if turned { -1.0 } else { 1.0 },
            if turned { paper.width - at.0 } else { at.0 },
            if turned {
                baseline
            } else {
                paper.height - baseline
            },
        ]);
        content.push_str(&format!(
            "BT /F{slot} {} Tf 0 0 0 rg {} Tm ({}) Tj ET\n",
            num(size),
            matrix_text(m),
            winansi(value)
        ));
    }
}

fn matrix_text(m: Matrix) -> String {
    m.0.iter().map(|v| num(*v)).collect::<Vec<_>>().join(" ")
}

/// The characters of Windows-1252 at 0x80 to 0x9F, which WinAnsiEncoding has where Latin-1 has controls.
const WIN_1252: [(char, u8); 27] = [
    ('\u{20AC}', 0x80),
    ('\u{201A}', 0x82),
    ('\u{0192}', 0x83),
    ('\u{201E}', 0x84),
    ('\u{2026}', 0x85),
    ('\u{2020}', 0x86),
    ('\u{2021}', 0x87),
    ('\u{02C6}', 0x88),
    ('\u{2030}', 0x89),
    ('\u{0160}', 0x8A),
    ('\u{2039}', 0x8B),
    ('\u{0152}', 0x8C),
    ('\u{017D}', 0x8E),
    ('\u{2018}', 0x91),
    ('\u{2019}', 0x92),
    ('\u{201C}', 0x93),
    ('\u{201D}', 0x94),
    ('\u{2022}', 0x95),
    ('\u{2013}', 0x96),
    ('\u{2014}', 0x97),
    ('\u{02DC}', 0x98),
    ('\u{2122}', 0x99),
    ('\u{0161}', 0x9A),
    ('\u{203A}', 0x9B),
    ('\u{0153}', 0x9C),
    ('\u{017E}', 0x9E),
    ('\u{0178}', 0x9F),
];

/// `text` as the bytes of a literal string in a font with WinAnsiEncoding: Windows-1252 as it is, anything else a question
/// mark. The Turkish letters of the dotted and dotless i, s and g are not in it: they need an embedded font.
fn winansi(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let code = c as u32;
        let byte = match code {
            0x20..=0x7E | 0xA0..=0xFF => code as u8,
            _ => WIN_1252
                .iter()
                .find(|(ch, _)| *ch == c)
                .map_or(b'?', |(_, byte)| *byte),
        };
        match byte {
            b'\\' | b'(' | b')' => {
                out.push('\\');
                out.push(byte as char);
            }
            0x20..=0x7E => out.push(byte as char),
            _ => out.push_str(&format!("\\{byte:03o}")),
        }
    }
    out
}

/// A path through `points` (PDF space), closed or not, filled with the even-odd rule and/or stroked.
fn path(
    content: &mut String,
    points: &[(f64, f64)],
    close: bool,
    fill: Option<TestColor>,
    stroke: Option<(TestColor, f64)>,
) {
    content.push_str("q ");
    if let Some(color) = fill {
        content.push_str(&format!("{} rg ", color.components()));
    }
    if let Some((color, width)) = stroke {
        content.push_str(&format!("{} RG {} w ", color.components(), num(width)));
    }
    for (i, (x, y)) in points.iter().enumerate() {
        content.push_str(&format!(
            "{} {} {} ",
            num(*x),
            num(*y),
            if i == 0 { "m" } else { "l" }
        ));
    }
    if close {
        content.push_str("h ");
    }
    content.push_str(match (fill.is_some(), stroke.is_some()) {
        (true, true) => "B*",
        (true, false) => "f*",
        _ => "S",
    });
    content.push_str(" Q\n");
}

/// The blank-back dot: a circle of half a point in near-white.
fn dot(content: &mut String, c: (f64, f64)) {
    let (r, k) = (MARK_RADIUS, MARK_RADIUS * CIRCLE);
    let (x, y) = c;
    let n = |v: f64| num(v);
    content.push_str(&format!(
        "q {} rg {} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h f* Q\n",
        TestColor::gray(250).components(),
        n(x + r), n(y),
        n(x + r), n(y + k), n(x + k), n(y + r), n(x), n(y + r),
        n(x - k), n(y + r), n(x - r), n(y + k), n(x - r), n(y),
        n(x - r), n(y - k), n(x - k), n(y - r), n(x), n(y - r),
        n(x + k), n(y - r), n(x + r), n(y - k), n(x + r), n(y),
    ));
}
