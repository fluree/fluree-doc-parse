//! Any document to Fluree document elements: its format told from its
//! bytes, and from its name or declared media type where they cannot tell,
//! then read by the reader for it.
//!
//! ```no_run
//! use fluree_doc_read::{detect, read, Hint, Kind, Options};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("minutes.odt")?;
//! let hint = Hint::named("minutes.odt");
//! match detect(&bytes, &hint) {
//!     // Laid out as pages, with their geometry: `fluree-doc-pdf`,
//!     // `fluree-doc-xps`, `fluree-doc-image`; a message and its
//!     // attachments: `fluree-doc-email`; a recording, heard by a model:
//!     // `fluree-doc-media`.
//!     Kind::Pdf | Kind::Xps | Kind::Image | Kind::Email | Kind::Media => { /* … */ }
//!     kind => {
//!         let reading = read(bytes, kind, &hint, &Options::default())?;
//!         println!("{} elements", reading.elements.len());
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! [`detect`] is the routing `fdoc convert` reads every input by, so a
//! caller and the CLI send a file to the same reader. [`read`] reads every
//! format that is not laid out as pages: their elements carry no geometry
//! (`bbox: None`), and the [text projection](https://github.com/fluree/fluree-doc-parse/blob/main/docs/concepts/text-projection.md)
//! of what it returns is the same as `fdoc convert -f text`'s. A new
//! format gains a [`Kind`] and a reader here, so a caller that hands
//! [`read`] whatever it does not read itself reads the new format without
//! a change.
//!
//! The pictures a DOCX, an XLSX, a PowerPoint deck (PPTX or 97-2003), an
//! OpenDocument file, an EPUB or a web archive places in its flow are listed
//! unread unless the caller reads them ([`read_with`] and an [`ImagesReader`]), as `fdoc`
//! does with OCR or a model.
//!
//! Records are told here too: [`route`] says where a file of the kind
//! [`detect`] told goes once records are looked for, to the record reader
//! (an XML or JSON record, a media asset), to the reader of the XML
//! document vocabulary it is written in, or to the reader of its kind,
//! with a reading plan given or not. Reading a record is the caller's,
//! with `fluree-doc-record` and the plan that says which of its fields are
//! text.

mod detect;
mod read;
mod route;

pub use detect::{detect, refusal, Hint, Kind, EXTENSIONS};
pub use read::{
    read, read_any, read_with, ImagesRead, ImagesReader, NoImages, Options, ReadError, Reading,
};
pub use route::{holds_an_asset, is_html_element, route, Route};
