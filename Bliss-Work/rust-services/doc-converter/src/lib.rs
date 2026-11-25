//! Office Document Sandbox: the Rust port of `services/doc-converter`.
//!
//! Untrusted DOC/DOCX/XLS/XLSX/PPT/PPTX bytes go in; a PDF, or a JSON of sheet cell
//! text, or a closed-enum error code comes out. LibreOffice headless does the
//! conversion, exactly as before. Everything else here exists to contain it.

pub mod config;
pub mod convert;
pub mod errors;
pub mod metrics;
pub mod pycsv;
pub mod pyquirks;
pub mod server;
pub mod sheets;
pub mod spec;
pub mod validate;
