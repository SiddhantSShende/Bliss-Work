//! What each supported kind is, and how LibreOffice must open it.
//!
//! The import filter is PINNED per kind. Left to auto-detection LibreOffice picks
//! an import filter from the file's CONTENT, which would expose every importer it
//! has (RTF, ODF, SVG, ...) to hostile bytes. A file whose content does not match
//! its pinned filter simply fails to open — it fails closed.

pub const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
pub const ZIP_MAGIC: [u8; 4] = *b"PK\x03\x04";

/// Calc CSV export: UTF-8, "," / '"', header line 1, cell content AS DISPLAYED,
/// no formulas, and the last token -1 = every sheet to its own file.
pub const CSV_FILTER: &str =
    "csv:Text - txt - csv (StarCalc):44,34,76,1,,0,false,true,true,false,false,-1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Artifact {
    Pdf,
    Sheets,
}

impl Artifact {
    /// Value of the `X-Preview-Kind` response header.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Sheets => "sheets",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Sheets => "application/json",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub kind: &'static str,
    pub magic: &'static [u8],
    pub infilter: &'static str,
    pub artifact: Artifact,
    pub convert_to: &'static str,
}

impl Spec {
    pub fn is_zip(&self) -> bool {
        self.magic == ZIP_MAGIC
    }
}

const SPECS: [Spec; 6] = [
    Spec {
        kind: "doc",
        magic: &OLE_MAGIC,
        infilter: "MS Word 97",
        artifact: Artifact::Pdf,
        convert_to: "pdf:writer_pdf_Export",
    },
    Spec {
        kind: "docx",
        magic: &ZIP_MAGIC,
        infilter: "MS Word 2007 XML",
        artifact: Artifact::Pdf,
        convert_to: "pdf:writer_pdf_Export",
    },
    Spec {
        kind: "ppt",
        magic: &OLE_MAGIC,
        infilter: "MS PowerPoint 97",
        artifact: Artifact::Pdf,
        convert_to: "pdf:impress_pdf_Export",
    },
    Spec {
        kind: "pptx",
        magic: &ZIP_MAGIC,
        infilter: "Impress MS PowerPoint 2007 XML",
        artifact: Artifact::Pdf,
        convert_to: "pdf:impress_pdf_Export",
    },
    Spec {
        kind: "xls",
        magic: &OLE_MAGIC,
        infilter: "MS Excel 97",
        artifact: Artifact::Sheets,
        convert_to: CSV_FILTER,
    },
    Spec {
        kind: "xlsx",
        magic: &ZIP_MAGIC,
        infilter: "Calc MS Excel 2007 XML",
        artifact: Artifact::Sheets,
        convert_to: CSV_FILTER,
    },
];

/// Exact, case-sensitive lookup.
pub fn lookup(kind: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.kind == kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_six_kinds_and_only_those() {
        for k in ["doc", "docx", "ppt", "pptx", "xls", "xlsx"] {
            assert!(lookup(k).is_some(), "{k}");
        }
        for k in ["", "DOCX", "pdf", "rtf", "odt", "zip", "docx "] {
            assert!(lookup(k).is_none(), "{k:?}");
        }
    }

    #[test]
    fn magic_and_artifact_per_kind() {
        assert!(lookup("docx").unwrap().is_zip() && !lookup("doc").unwrap().is_zip());
        assert_eq!(lookup("xlsx").unwrap().artifact, Artifact::Sheets);
        assert_eq!(lookup("pptx").unwrap().artifact, Artifact::Pdf);
        assert_eq!(lookup("ppt").unwrap().infilter, "MS PowerPoint 97");
        assert_eq!(lookup("xls").unwrap().convert_to, CSV_FILTER);
    }
}
