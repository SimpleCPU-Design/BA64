//! Program image data model
//!
//! The layout stage produces a list of sections with final addresses.
//! The image writer turns that list into '.bin' and '.hex' files.

/// Start of the RAM region. The image always starts here.
pub const RAM_BASE: u64 = 0x8000_0000;

/// Architectural RAM size: 256 MB
pub const RAM_SIZE: u64 = 256 * 1024 * 1024;

/// First address past the end of RAM.
pub const RAM_END: u64 = RAM_BASE + RAM_SIZE;

/// Every section starts on this bound.
pub const SECTION_ALIGN: u64 = 8;

/// The four sections, in image order. The derived Ord follows the
/// declaration order. Text < Rodata < Data < Bss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SectionKind {
    Text,
    Rodata,
    Data,
    Bss,
}

impl SectionKind {
    /// Name as written on the assembly source
    pub fn name(self) -> &'static str {
        match self {
            SectionKind::Text => ".text",
            SectionKind::Rodata => ".rodata",
            SectionKind::Data => ".data",
            SectionKind::Bss => ".bss",
        }
    }
}

/// What a section holds. '.bss' only has size, its contents are zero.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Contents {
    Bytes(Vec<u8>),
    Zero(u64),
}

/// One section with its final base address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    kind: SectionKind,
    base: u64,
    contents: Contents,
}

impl Section {
    /// '.text', '.rodata' or '.data' with explicit bytes
    ///
    /// Panics if called with '.bss'
    pub fn with_bytes(kind: SectionKind, base: u64, bytes: Vec<u8>) -> Self {
        assert!(
            kind != SectionKind::Bss,
            ".bss has no explicit bytes; use Section::Bss"
        );
        Section {
            kind,
            base,
            contents: Contents::Bytes(bytes),
        }
    }

    /// '.bss' of the given size, it is written to image as zeros.
    pub fn bss(base: u64, size: u64) -> Self {
        Section {
            kind: SectionKind::Bss,
            base,
            contents: Contents::Zero(size),
        }
    }

    pub fn kind(&self) -> SectionKind {
        self.kind
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn size(&self) -> u64 {
        match &self.contents {
            Contents::Bytes(b) => b.len() as u64,
            Contents::Zero(n) => *n,
        }
    }

    pub fn end(&self) -> u64 {
        self.base + self.size()
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        match &self.contents {
            Contents::Bytes(b) => Some(b),
            Contents::Zero(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_order_follows_image_order() {
        assert!(SectionKind::Text < SectionKind::Rodata);
        assert!(SectionKind::Rodata < SectionKind::Data);
        assert!(SectionKind::Data < SectionKind::Bss);
    }

    #[test]
    fn size_and_end() {
        let t = Section::with_bytes(SectionKind::Text, RAM_BASE, vec![0; 12]);
        assert_eq!(t.size(), 12);
        assert_eq!(t.end(), RAM_BASE + 12);
        assert!(t.bytes().is_some());

        let b = Section::bss(RAM_BASE + 16, 32);
        assert_eq!(b.size(), 32);
        assert_eq!(b.end(), RAM_BASE + 48);
        assert!(b.bytes().is_none());
    }

    #[test]
    #[should_panic]
    fn bss_with_bytes_panics() {
        Section::with_bytes(SectionKind::Bss, RAM_BASE, vec![0; 8]);
    }
}
