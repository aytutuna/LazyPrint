//! The sheet writer's pages, checked by where they put things. The Windows tests render the PDF with PDFium and look at the
//! pixels at a few points; here the content of each page is followed through its matrices, and a point is "in" a thing when
//! the thing's quadrilateral on the paper holds it. The points, and the colors they stand for, are the Windows tests'.

use lazy_pdf_filters::flate::inflate;
use lazy_pdf_syntax::{DecodeError, Document, Filters, Object, Parm};
use lazyprint_layout::{
    LayoutInsets, LayoutOptions, LayoutRect, LayoutSize, Placement, PrintableArea, SheetSide,
    SourcePage, plan_sheets,
};
use lazyprint_sheet::{
    DocumentSource, Matrix, PageRenderer, Picture, SheetWriter, TestColor, TestPageItem,
};
use sha2::{Digest, Sha256};

struct Inflate;

impl Filters for Inflate {
    fn decode(
        &self,
        filter: &[u8],
        _parms: &[(Vec<u8>, Parm)],
        data: &[u8],
        max_size: usize,
        strict: bool,
    ) -> Result<Vec<u8>, DecodeError> {
        match filter {
            b"FlateDecode" | b"Fl" => {
                inflate(data, max_size as u64, strict).map_err(|e| DecodeError::Damaged(e.message))
            }
            other => Err(DecodeError::Unsupported(
                String::from_utf8_lossy(other).into_owned(),
            )),
        }
    }

    fn flate(&self, data: &[u8]) -> Vec<u8> {
        lazy_pdf_filters::encode::flate(data, 6)
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../testdata/sheet-pdf");
    let bytes = std::fs::read(dir.join(name)).unwrap();
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(sums.contains(&format!("{hash} *{name}")), "{name}");
    bytes
}

fn open(bytes: Vec<u8>) -> Document {
    Document::open(bytes, Box::new(Inflate)).unwrap()
}

fn source(name: &str, user_turns: &[u8]) -> DocumentSource {
    DocumentSource {
        pdf: Some(open(fixture(name))),
        user_turns: user_turns.to_vec(),
    }
}

/// The renderer of documents that are pictures: 600 x 300 pixels, red on the left half and blue on the right.
struct Halves;

impl PageRenderer for Halves {
    fn render(
        &mut self,
        _: usize,
        _: usize,
        _: Option<LayoutRect>,
        w: usize,
        h: usize,
    ) -> Option<Picture> {
        let mut rgb = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                rgb.extend(if x < w / 2 { [255, 0, 0] } else { [0, 0, 255] });
            }
        }
        Some(Picture {
            width: w,
            height: h,
            rgb,
            alpha: None,
        })
    }
}

struct Nothing;

impl PageRenderer for Nothing {
    fn render(
        &mut self,
        _: usize,
        _: usize,
        _: Option<LayoutRect>,
        _: usize,
        _: usize,
    ) -> Option<Picture> {
        None
    }
}

const LETTER: PrintableArea = PrintableArea {
    paper: LayoutSize {
        width: 612.0,
        height: 792.0,
    },
    margins: LayoutInsets {
        top: 0.0,
        left: 0.0,
        bottom: 0.0,
        right: 0.0,
    },
};

fn rect(x: f64, y: f64, width: f64, height: f64) -> LayoutRect {
    LayoutRect {
        x,
        y,
        width,
        height,
    }
}

fn place(
    document: usize,
    index: usize,
    frame: LayoutRect,
    turns: u8,
    crop: Option<LayoutRect>,
) -> Placement {
    Placement {
        page: SourcePage {
            document,
            index,
            size: LayoutSize {
                width: 612.0,
                height: 792.0,
            },
        },
        frame,
        turns,
        crop,
    }
}

fn side(placements: Vec<Placement>) -> SheetSide {
    SheetSide {
        placements,
        ..SheetSide::default()
    }
}

// MARK: Reading a page back

type Quad = [(f64, f64); 4];

/// What the first page puts on the paper: the quadrilaterals of its forms and images (y down, as pixels), and its path
/// operations.
struct Seen {
    forms: Vec<(String, Quad, Matrix, [f64; 4])>,
    images: Vec<Quad>,
    ops: Vec<(String, Vec<f64>)>,
    paper: (f64, f64),
    count: usize,
}

fn tokens(content: &str) -> Vec<&str> {
    content.split_ascii_whitespace().collect()
}

fn read(pdf: Vec<u8>) -> Seen {
    let mut document = open(pdf);
    let pages = document.pages();
    let page = &pages[0];
    let media = page.media_box(&mut document);
    let paper = (media.width(), media.height());
    let content = String::from_utf8(page.contents(&mut document)).unwrap();
    let resources = page.resources(&mut document).unwrap();
    let xobjects = document.dict_of(&resources, "XObject").unwrap_or_default();
    let mut seen = Seen {
        forms: vec![],
        images: vec![],
        ops: vec![],
        paper,
        count: pages.len(),
    };
    let mut stack = vec![Matrix::IDENTITY];
    let mut numbers: Vec<f64> = vec![];
    let mut name = String::new();
    for token in tokens(&content) {
        if let Ok(n) = token.parse::<f64>() {
            numbers.push(n);
            continue;
        }
        if let Some(stripped) = token.strip_prefix('/') {
            name = stripped.to_string();
            numbers.clear();
            continue;
        }
        match token {
            "q" => stack.push(*stack.last().unwrap()),
            "Q" => {
                stack.pop();
            }
            "cm" => {
                let m = Matrix([
                    numbers[0], numbers[1], numbers[2], numbers[3], numbers[4], numbers[5],
                ]);
                let top = stack.last_mut().unwrap();
                *top = m.then(*top);
            }
            "Do" => {
                let ctm = *stack.last().unwrap();
                let Some(Object::Ref(r)) = xobjects.get(&name) else {
                    panic!("{name} is not an XObject of the page");
                };
                let object = document.get(r.number).unwrap();
                let Object::Stream(stream) = &*object else {
                    panic!("{name} is not a stream");
                };
                let to_paper = |m: &Matrix, x: f64, y: f64| {
                    let (px, py) = m.then(ctm).apply(x, y);
                    (px, paper.1 - py)
                };
                if stream
                    .dict
                    .get("Subtype")
                    .and_then(Object::as_name)
                    .is_some_and(|n| n.is("Form"))
                {
                    let b: Vec<f64> = document
                        .rect(stream.dict.get("BBox").unwrap())
                        .map(|r| vec![r.left, r.bottom, r.right, r.top])
                        .unwrap();
                    let m = match stream.dict.get("Matrix").and_then(Object::as_array) {
                        Some(a) => {
                            let v: Vec<f64> =
                                a.iter().map(|n| n.as_number().unwrap().value()).collect();
                            Matrix([v[0], v[1], v[2], v[3], v[4], v[5]])
                        }
                        None => Matrix::IDENTITY,
                    };
                    let quad = [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])]
                        .map(|(x, y)| to_paper(&m, x, y));
                    seen.forms
                        .push((name.clone(), quad, m.then(ctm), [b[0], b[1], b[2], b[3]]));
                } else {
                    let quad = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
                        .map(|(x, y)| to_paper(&Matrix::IDENTITY, x, y));
                    seen.images.push(quad);
                }
            }
            "m" | "l" | "h" | "f*" | "S" | "B*" | "c" | "rg" | "RG" | "w" | "Tm" | "Tf" | "Tj"
            | "BT" | "ET" => {
                seen.ops.push((token.to_string(), numbers.clone()));
            }
            _ => {}
        }
        numbers.clear();
    }
    seen
}

fn cross(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn inside(quad: &Quad, p: (f64, f64)) -> bool {
    let signs: Vec<f64> = (0..4)
        .map(|i| cross(quad[i], quad[(i + 1) % 4], p))
        .collect();
    signs.iter().all(|s| *s >= -1e-6) || signs.iter().all(|s| *s <= 1e-6)
}

/// The quadrilateral on the paper (y down) of a rectangle of page space, through a form's matrix and its place.
fn on_paper(seen: &Seen, to_paper: &Matrix, r: [f64; 4]) -> Quad {
    [(r[0], r[1]), (r[2], r[1]), (r[2], r[3]), (r[0], r[3])].map(|(x, y)| {
        let (px, py) = to_paper.apply(x, y);
        (px, seen.paper.1 - py)
    })
}

fn shown_in_any(seen: &Seen, p: (f64, f64)) -> bool {
    seen.forms.iter().any(|f| inside(&f.1, p)) || seen.images.iter().any(|q| inside(q, p))
}

fn write(
    sources: Vec<DocumentSource>,
    sides: &[(&SheetSide, PrintableArea)],
    items: &[TestPageItem],
    turned: bool,
) -> Vec<u8> {
    let mut writer = SheetWriter::new(sources, Nothing);
    for (side, area) in sides {
        writer.add_side(side, *area, 150.0, items, false, turned);
    }
    writer.save()
}

fn one(sources: Vec<DocumentSource>, placements: Vec<Placement>) -> Seen {
    read(write(sources, &[(&side(placements), LETTER)], &[], false))
}

fn text(pdf: &[u8]) -> String {
    pdf.iter().map(|&b| b as char).collect()
}

// MARK: Tests

#[test]
fn every_side_is_a_page_the_size_of_the_paper() {
    let a4 = PrintableArea {
        paper: LayoutSize {
            width: 595.0,
            height: 842.0,
        },
        ..LETTER
    };
    let s = side(vec![place(0, 0, rect(0.0, 0.0, 595.0, 842.0), 0, None)]);
    let pdf = write(
        vec![source("mixed.pdf", &[])],
        &[(&s, a4), (&s, LETTER), (&s, a4)],
        &[],
        false,
    );
    let mut document = open(pdf);
    let pages = document.pages();
    assert_eq!(pages.len(), 3);
    let sizes: Vec<(f64, f64)> = pages
        .iter()
        .map(|p| {
            let m = p.media_box(&mut document);
            (m.width(), m.height())
        })
        .collect();
    assert_eq!(sizes, [(595.0, 842.0), (612.0, 792.0), (595.0, 842.0)]);
}

#[test]
fn two_pages_land_in_their_halves() {
    let seen = one(
        vec![source("mixed.pdf", &[])],
        vec![
            place(0, 0, rect(153.0, 0.0, 306.0, 396.0), 0, None),
            place(0, 2, rect(153.0, 396.0, 306.0, 396.0), 0, None),
        ],
    );
    assert_eq!(seen.forms.len(), 2);
    assert!(inside(&seen.forms[0].1, (306.0, 198.0)), "top half");
    assert!(!inside(&seen.forms[0].1, (306.0, 594.0)));
    assert!(inside(&seen.forms[1].1, (306.0, 594.0)), "bottom half");
    assert!(!shown_in_any(&seen, (40.0, 198.0)), "left of the top half");
    assert!(
        !shown_in_any(&seen, (570.0, 594.0)),
        "right of the bottom half"
    );
}

#[test]
fn a_placed_pdf_page_stays_vector() {
    let pdf = write(
        vec![source("mixed.pdf", &[])],
        &[(
            &side(vec![place(0, 0, rect(153.0, 0.0, 306.0, 396.0), 1, None)]),
            LETTER,
        )],
        &[],
        false,
    );
    let text = text(&pdf);
    assert!(text.contains("/Subtype /Form"));
    assert!(!text.contains("/Subtype /Image"));
}

#[test]
fn a_picture_page_is_an_image() {
    let mut writer = SheetWriter::new(
        vec![DocumentSource {
            pdf: None,
            user_turns: vec![],
        }],
        Halves,
    );
    writer.add_side(
        &side(vec![place(0, 0, rect(0.0, 0.0, 144.0, 72.0), 0, None)]),
        LETTER,
        150.0,
        &[],
        false,
        false,
    );
    let text = text(&writer.save());
    assert!(text.contains("/Subtype /Image"));
}

#[test]
fn a_page_pdf_cannot_give_is_drawn_as_the_picture_the_renderer_makes() {
    let mut writer = SheetWriter::new(
        vec![DocumentSource {
            pdf: None,
            user_turns: vec![],
        }],
        Nothing,
    );
    writer.add_side(
        &side(vec![place(0, 0, rect(0.0, 0.0, 144.0, 72.0), 0, None)]),
        LETTER,
        150.0,
        &[],
        false,
        false,
    );
    let seen = read(writer.save());
    assert!(seen.forms.is_empty() && seen.images.is_empty());
}

#[test]
fn a_landscape_page_is_turned_onto_the_portrait_sheet() {
    let pages = [SourcePage {
        document: 0,
        index: 0,
        size: LayoutSize {
            width: 792.0,
            height: 612.0,
        },
    }];
    let plan = plan_sheets(&pages, &LayoutOptions::default(), LETTER);
    let seen = one(
        vec![source("rotated.pdf", &[])],
        plan.sheets[0].front.placements.clone(),
    );
    let form = &seen.forms[0];
    // The yellow band is the page's top 100 points; the page lies on its side, so the band is at the top of the paper.
    let band = on_paper(&seen, &form.2, [0.0, 692.0, 612.0, 792.0]);
    assert!(inside(&band, (306.0, 20.0)), "top");
    assert!(!inside(&band, (306.0, 400.0)));
    assert!(inside(&form.1, (306.0, 400.0)), "middle");
    assert!(
        inside(&form.1, (20.0, 700.0)) && !inside(&band, (20.0, 700.0)),
        "bottom left"
    );
}

/// A 2:1 page, red on its left half and blue on its right, turned in a frame the shape of the turned page.
#[test]
fn quarter_turns_of_a_picture_are_clockwise() {
    let cases = [
        (0u8, (206.0, 396.0), (406.0, 396.0)),
        (1, (306.0, 296.0), (306.0, 496.0)),
        (2, (406.0, 396.0), (206.0, 396.0)),
        (3, (306.0, 496.0), (306.0, 296.0)),
    ];
    for (turns, red, blue) in cases {
        let frame = if turns % 2 == 1 {
            rect(206.0, 196.0, 200.0, 400.0)
        } else {
            rect(106.0, 296.0, 400.0, 200.0)
        };
        let mut writer = SheetWriter::new(
            vec![DocumentSource {
                pdf: None,
                user_turns: vec![],
            }],
            Halves,
        );
        writer.add_side(
            &side(vec![place(0, 0, frame, turns, None)]),
            LETTER,
            150.0,
            &[],
            false,
            false,
        );
        let seen = read(writer.save());
        let quad = seen.images[0];
        // The image is the unit square with its top row at y = 1: its left half is x < 0.5.
        let at = |u: f64| {
            // The quad's corners are (0,0), (1,0), (1,1), (0,1) of the image; interpolate across it.
            let (x0, y0) = quad[0];
            let (x1, y1) = quad[1];
            let (x3, y3) = quad[3];
            (
                x0 + (x1 - x0) * u + (x3 - x0) * 0.5,
                y0 + (y1 - y0) * u + (y3 - y0) * 0.5,
            )
        };
        let (rx, ry) = at(0.25);
        let (bx, by) = at(0.75);
        assert!(
            (rx - red.0).abs() < 1.0 && (ry - red.1).abs() < 1.0,
            "turns {turns}: red at ({rx}, {ry})"
        );
        assert!(
            (bx - blue.0).abs() < 1.0 && (by - blue.1).abs() < 1.0,
            "turns {turns}: blue at ({bx}, {by})"
        );
    }
}

/// rotated.pdf shows a green page with a yellow band on its right edge, which each quarter turn clockwise moves round.
#[test]
fn quarter_turns_of_a_pdf_page_are_clockwise() {
    let cases = [
        (0u8, (480.0, 396.0)),
        (1, (306.0, 570.0)),
        (2, (130.0, 396.0)),
        (3, (306.0, 222.0)),
    ];
    for (turns, probe) in cases {
        let frame = if turns % 2 == 1 {
            rect(153.0, 198.0, 306.0, 396.0)
        } else {
            rect(108.0, 243.0, 396.0, 306.0)
        };
        let seen = one(
            vec![source("rotated.pdf", &[])],
            vec![place(0, 0, frame, turns, None)],
        );
        let form = &seen.forms[0];
        let band = on_paper(&seen, &form.2, [0.0, 692.0, 612.0, 792.0]);
        assert!(inside(&band, probe), "turns {turns}: the band");
        assert!(
            inside(&form.1, (306.0, 396.0)) && !inside(&band, (306.0, 396.0)),
            "turns {turns}: the middle"
        );
    }
}

/// The same band as above, with the page turned by the user and the placement not turned.
#[test]
fn a_pdf_page_the_user_turned_is_drawn_turned() {
    let cases = [
        (0u8, (480.0, 396.0)),
        (1, (306.0, 570.0)),
        (2, (130.0, 396.0)),
        (3, (306.0, 222.0)),
    ];
    for (turns, probe) in cases {
        let frame = if turns % 2 == 1 {
            rect(153.0, 198.0, 306.0, 396.0)
        } else {
            rect(108.0, 243.0, 396.0, 306.0)
        };
        let pdf = write(
            vec![source("rotated.pdf", &[turns])],
            &[(&side(vec![place(0, 0, frame, 0, None)]), LETTER)],
            &[],
            false,
        );
        assert!(!text(&pdf).contains("/Subtype /Image"));
        let seen = read(pdf);
        let form = &seen.forms[0];
        let band = on_paper(&seen, &form.2, [0.0, 692.0, 612.0, 792.0]);
        assert!(inside(&band, probe), "user turns {turns}: the band");
        assert!(
            inside(&form.1, (306.0, 396.0)) && !inside(&band, (306.0, 396.0)),
            "user turns {turns}: the middle"
        );
    }
}

#[test]
fn a_crop_of_a_pdf_page_the_user_turned_is_on_the_turned_page() {
    let seen = one(
        vec![source("rotated.pdf", &[1])],
        vec![place(
            0,
            0,
            rect(0.0, 100.0, 612.0, 100.0),
            0,
            Some(rect(0.0, 692.0, 612.0, 100.0)),
        )],
    );
    let form = &seen.forms[0];
    let band = on_paper(&seen, &form.2, [0.0, 692.0, 612.0, 792.0]);
    assert!(
        inside(&form.1, (300.0, 150.0)) && inside(&band, (300.0, 150.0)),
        "the band"
    );
    assert!(!shown_in_any(&seen, (300.0, 300.0)), "below it");
}

#[test]
fn a_pdf_crop_shows_only_its_part_of_the_page() {
    let band_crop = rect(692.0, 0.0, 100.0, 612.0);
    let seen = one(
        vec![source("rotated.pdf", &[])],
        vec![place(
            0,
            0,
            rect(100.0, 100.0, 100.0, 612.0),
            0,
            Some(band_crop),
        )],
    );
    let form = &seen.forms[0];
    let band = on_paper(&seen, &form.2, [0.0, 692.0, 612.0, 792.0]);
    for probe in [(110.0, 110.0), (190.0, 700.0)] {
        assert!(inside(&form.1, probe) && inside(&band, probe), "{probe:?}");
    }
    assert!(!shown_in_any(&seen, (300.0, 300.0)), "beside it");
}

#[test]
fn a_border_and_items_are_drawn() {
    let s = SheetSide {
        placements: vec![place(0, 0, rect(100.0, 500.0, 200.0, 200.0), 0, None)],
        borders: true,
        cut_cells: vec![],
    };
    let items = [TestPageItem::Rect {
        bounds: rect(400.0, 500.0, 50.0, 50.0),
        fill: TestColor { r: 0, g: 0, b: 255 },
    }];
    let upright = read(write(
        vec![source("mixed.pdf", &[])],
        &[(&s, LETTER)],
        &items,
        false,
    ));
    let turned = read(write(
        vec![source("mixed.pdf", &[])],
        &[(&s, LETTER)],
        &items,
        true,
    ));
    let filled = |seen: &Seen| -> Vec<(f64, f64)> {
        // The points of the path filled blue, in pixels (y down).
        let mut points = Vec::new();
        let mut current: Vec<(f64, f64)> = Vec::new();
        for (op, n) in &seen.ops {
            match op.as_str() {
                "m" => current = vec![(n[0], seen.paper.1 - n[1])],
                "l" => current.push((n[0], seen.paper.1 - n[1])),
                "f*" => points = std::mem::take(&mut current),
                _ => {}
            }
        }
        points
    };
    let blue_upright: Quad = filled(&upright).try_into().unwrap();
    let blue_turned: Quad = filled(&turned).try_into().unwrap();
    assert!(inside(&blue_upright, (425.0, 525.0)), "the rectangle");
    assert!(
        inside(&blue_turned, (612.0 - 425.0, 792.0 - 525.0)),
        "the rectangle, turned"
    );
    assert!(
        !inside(&blue_upright, (612.0 - 425.0, 792.0 - 525.0)),
        "where the turned one lies"
    );
    // The border is the frame's outline, gray, and is not turned with the rest of a turned side.
    let strokes = |seen: &Seen| -> Vec<Vec<f64>> {
        seen.ops
            .iter()
            .filter(|(op, _)| op == "RG")
            .map(|(_, n)| n.clone())
            .collect()
    };
    assert_eq!(strokes(&upright).len(), 1);
    assert!((strokes(&upright)[0][0] - 128.0 / 255.0).abs() < 1e-3);
    let outline = |seen: &Seen| -> Vec<(String, Vec<f64>)> {
        let at = seen.ops.iter().position(|(op, _)| op == "RG").unwrap();
        seen.ops[at..]
            .iter()
            .take_while(|(op, _)| op != "S")
            .cloned()
            .collect()
    };
    assert_eq!(outline(&upright), outline(&turned));
    let corner = outline(&upright)
        .iter()
        .find(|(op, _)| op == "m")
        .unwrap()
        .1
        .clone();
    assert_eq!(corner, [100.0, 792.0 - 500.0]);
}

#[test]
fn an_annotation_on_a_page_is_drawn() {
    let pdf = write(
        vec![source("annotated.pdf", &[])],
        &[(
            &side(vec![place(0, 0, rect(0.0, 0.0, 612.0, 792.0), 0, None)]),
            LETTER,
        )],
        &[],
        false,
    );
    let seen = read(pdf);
    // The form is the whole page at its own size, and the square's appearance is drawn into it at its rectangle,
    // [100 400 300 600]: on the paper that covers (200, 292) and not (400, 292).
    let form = &seen.forms[0];
    assert!(inside(&form.1, (400.0, 292.0)));
    let square = on_paper(&seen, &form.2, [100.0, 400.0, 300.0, 600.0]);
    assert!(inside(&square, (200.0, 292.0)) && !inside(&square, (400.0, 292.0)));
}

#[test]
fn a_page_placed_again_is_copied_once() {
    let s = side(vec![place(0, 0, rect(0.0, 0.0, 612.0, 792.0), 0, None)]);
    let pdf = write(
        vec![source("red-letter.pdf", &[])],
        &[
            (&s, LETTER),
            (&s, LETTER),
            (&s, LETTER),
            (&s, LETTER),
            (&s, LETTER),
        ],
        &[],
        false,
    );
    assert_eq!(text(&pdf).matches("/Subtype /Form").count(), 1);
    assert_eq!(read(pdf).count, 5);
}

#[test]
fn the_strip_the_printer_cannot_print_is_drawn() {
    let area = PrintableArea {
        margins: LayoutInsets::all(100.0),
        ..LETTER
    };
    let s = side(vec![place(0, 0, rect(0.0, 0.0, 612.0, 792.0), 0, None)]);
    let seen = read(write(
        vec![source("mixed.pdf", &[])],
        &[(&s, area)],
        &[],
        false,
    ));
    assert!(inside(&seen.forms[0].1, (50.0, 50.0)), "the printer's edge");
    assert!(
        inside(&seen.forms[0].1, (300.0, 300.0)),
        "inside the printable area"
    );
}

#[test]
fn cut_marks_and_the_blank_back_dot_are_paths() {
    let s = SheetSide {
        placements: vec![],
        borders: false,
        cut_cells: vec![rect(100.0, 100.0, 200.0, 300.0)],
    };
    let mut writer = SheetWriter::new(vec![], Nothing);
    writer.add_side(&s, LETTER, 150.0, &[], true, false);
    let seen = read(writer.save());
    // Four corners, two marks each, then the dot's four curves.
    assert_eq!(seen.ops.iter().filter(|(op, _)| op == "S").count(), 8);
    assert_eq!(seen.ops.iter().filter(|(op, _)| op == "c").count(), 4);
    let first = seen.ops.iter().find(|(op, _)| op == "m").unwrap();
    assert_eq!(first.1, [100.0, 792.0 - 100.0]);
}

#[test]
fn text_items_use_the_standard_fonts_and_turn_with_a_turned_side() {
    let items = [
        TestPageItem::Text {
            value: "Caf\u{e9} (1) \u{20ac}".into(),
            at: (50.0, 100.0),
            size: 10.0,
            bold: true,
        },
        TestPageItem::Text {
            value: "Plain".into(),
            at: (50.0, 120.0),
            size: 10.0,
            bold: false,
        },
    ];
    let s = side(vec![]);
    let upright = write(vec![], &[(&s, LETTER)], &items, false);
    let turned = write(vec![], &[(&s, LETTER)], &items, true);
    let t = text(&upright);
    assert!(t.contains("/BaseFont /Helvetica-Bold") && t.contains("/BaseFont /Helvetica "));
    let baseline = 100.0 + 10.0 * 0.77;
    let first = |pdf: Vec<u8>| {
        read(pdf)
            .ops
            .iter()
            .find(|(op, _)| op == "Tm")
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(first(upright), [1.0, 0.0, 0.0, 1.0, 50.0, 792.0 - baseline]);
    assert_eq!(
        first(turned),
        [-1.0, 0.0, 0.0, -1.0, 612.0 - 50.0, baseline]
    );
}

#[test]
fn a_crop_box_away_from_the_corner_is_the_whole_page() {
    for (rotate, width, height, square) in [
        (0, 300.0, 400.0, (25.0, 375.0)),
        (90, 400.0, 300.0, (25.0, 25.0)),
    ] {
        let pdf = format!(
            "%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /CropBox [100 200 400 600] /Rotate {rotate} /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 56 >>\nstream\n0 0.6 0 rg 0 0 612 792 re f\n1 1 0 rg 100 200 50 50 re f\nendstream\nendobj\ntrailer\n<< /Size 5 /Root 1 0 R >>\n%%EOF\n"
        );
        let doc = DocumentSource {
            pdf: Some(open(pdf.into_bytes())),
            user_turns: vec![],
        };
        let seen = one(
            vec![doc],
            vec![place(0, 0, rect(0.0, 0.0, width, height), 0, None)],
        );
        let form = &seen.forms[0];
        let yellow = on_paper(&seen, &form.2, [100.0, 200.0, 150.0, 250.0]);
        assert!(
            inside(&yellow, square) && inside(&form.1, square),
            "{rotate}: the square"
        );
        assert!(
            inside(&form.1, (width / 2.0, height / 2.0)),
            "{rotate}: the page"
        );
        assert!(
            !shown_in_any(&seen, (width + 20.0, height / 2.0)),
            "{rotate}: beside the page"
        );
    }
}

/// A file of these objects (numbers from 1) with a correct table and the given trailer entries.
fn file(objects: &[&str], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.4
"
    .to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(
            format!(
                "{} 0 obj
{body}
endobj
",
                i + 1
            )
            .bytes(),
        );
    }
    let start = out.len();
    out.extend(
        format!(
            "xref
0 {}
0000000000 65535 f 
",
            objects.len() + 1
        )
        .bytes(),
    );
    for offset in offsets {
        out.extend(
            format!(
                "{offset:010} 00000 n 
"
            )
            .bytes(),
        );
    }
    out.extend(
        format!(
            "trailer
<< /Size {} /Root 1 0 R {trailer} >>
startxref
{start}
%%EOF
",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

#[test]
fn an_encrypted_pdf_is_not_opened_so_its_pages_are_drawn_as_pictures() {
    // The reader refuses an encrypted file until the crypt crate reads it, so the job gives such a document no PDF and the
    // renderer's pictures stand in for its pages.
    let pdf = file(
        &[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
            "<< /Filter /Standard /V 1 /R 2 /O (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa) /U (aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa) /P -4 >>",
        ],
        "/Encrypt 4 0 R /ID [<00> <00>]",
    );
    let Err(error) = Document::open(pdf, Box::new(Inflate)) else {
        panic!("an encrypted file opened");
    };
    assert_eq!(error.problem, lazy_pdf_syntax::Problem::Encrypted);
    let mut writer = SheetWriter::new(
        vec![DocumentSource {
            pdf: None,
            user_turns: vec![],
        }],
        Halves,
    );
    writer.add_side(
        &side(vec![place(0, 0, rect(0.0, 0.0, 100.0, 100.0), 0, None)]),
        LETTER,
        72.0,
        &[],
        false,
        false,
    );
    let seen = read(writer.save());
    assert_eq!((seen.forms.len(), seen.images.len()), (0, 1));
}

#[test]
fn text_in_windows_1252_keeps_its_dashes_quotes_and_euro_sign() {
    let items = [TestPageItem::Text {
        value: "HP \u{2013} B\u{fc}ro \u{20ac} \u{201c}x\u{201d} \u{2122} \u{131}".into(),
        at: (50.0, 100.0),
        size: 10.0,
        bold: false,
    }];
    let pdf = write(vec![], &[(&side(vec![]), LETTER)], &items, false);
    let mut document = open(pdf);
    let pages = document.pages();
    let content = String::from_utf8(pages[0].contents(&mut document)).unwrap();
    // 0x96 is the en dash, 0xFC u with diaeresis, 0x80 the euro, 0x93 and 0x94 the quotes, 0x99 the trade mark; the
    // dotless i is not in the encoding.
    assert!(
        content.contains(r"(HP \226 B\374ro \200 \223x\224 \231 ?)"),
        "{content}"
    );
}

/// The renderer of a document the user has turned: the picture comes turned, as the Windows renderer's does.
struct TurnedHalves(u8);

impl PageRenderer for TurnedHalves {
    fn render(
        &mut self,
        _: usize,
        _: usize,
        _: Option<LayoutRect>,
        w: usize,
        h: usize,
    ) -> Option<Picture> {
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f64 / w as f64, y as f64 / h as f64);
                let red = match self.0 {
                    0 => u < 0.5,
                    1 => v < 0.5,
                    2 => u >= 0.5,
                    _ => v >= 0.5,
                };
                rgb.extend(if red { [255, 0, 0] } else { [0, 0, 255] });
            }
        }
        Some(Picture {
            width: w,
            height: h,
            rgb,
            alpha: None,
        })
    }
}

#[test]
fn a_picture_the_user_turned_is_drawn_turned() {
    let cases = [
        (0u8, (206.0, 396.0), (406.0, 396.0)),
        (1, (306.0, 296.0), (306.0, 496.0)),
        (2, (406.0, 396.0), (206.0, 396.0)),
        (3, (306.0, 496.0), (306.0, 296.0)),
    ];
    for (turns, red, blue) in cases {
        let frame = if turns % 2 == 1 {
            rect(206.0, 196.0, 200.0, 400.0)
        } else {
            rect(106.0, 296.0, 400.0, 200.0)
        };
        let mut writer = SheetWriter::new(
            vec![DocumentSource {
                pdf: None,
                user_turns: vec![turns],
            }],
            TurnedHalves(turns),
        );
        writer.add_side(
            &side(vec![place(0, 0, frame, 0, None)]),
            LETTER,
            150.0,
            &[],
            false,
            false,
        );
        let quad = read(writer.save()).images[0];
        // The picture's own coordinates of a point on the paper: u across, v up from the bottom row.
        let unit = |p: (f64, f64)| {
            let (o, a, b) = (quad[0], quad[1], quad[3]);
            let (ax, ay, bx, by) = (a.0 - o.0, a.1 - o.1, b.0 - o.0, b.1 - o.1);
            let det = ax * by - ay * bx;
            let (dx, dy) = (p.0 - o.0, p.1 - o.1);
            ((dx * by - dy * bx) / det, (ax * dy - ay * dx) / det)
        };
        let is_red = |p: (f64, f64)| {
            let (u, v) = unit(p);
            let v = 1.0 - v; // from the top row
            match turns {
                0 => u < 0.5,
                1 => v < 0.5,
                2 => u >= 0.5,
                _ => v >= 0.5,
            }
        };
        assert!(is_red(red), "turns {turns}: red half");
        assert!(!is_red(blue), "turns {turns}: blue half");
    }
}
