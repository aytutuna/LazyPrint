// Required Notice: Copyright (c) 2026 Alazy Inc. (https://alazy.app)

//! The sheets of a job as the pages of one PDF, the way Lazy Print's Windows writer lays them out through PDFium: each
//! placed PDF page is a form with its own matrix and crop, so it stays vector; a picture is an image; borders, test page
//! items, cut marks and the blank-back dot are paths and text. Layout coordinates are points, top-left; the PDF's are
//! bottom-left, which the last step of every matrix flips. A page that cannot be taken over is drawn as the picture the
//! renderer makes of it.

mod matrix;
mod sheet;

pub use matrix::Matrix;
pub use sheet::{
    DocumentSource, PageRenderer, Picture, SheetWriter, TestColor, TestPageItem, arrow_shape,
    unturn,
};
