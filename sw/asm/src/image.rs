//! Program image writer
//!
//! Turns laid-out list of sections into flat byte buffer that
//! both '.bin' and '.hex' are derived from

use std::fmt;
use std::fmt::Write as _;

use crate::section::{RAM_BASE, RAM_END, SECTION_ALIGN, Section, SectionKind};

/// Errors from building an image.
///
/// Only 'TooLarge' can be caused by the user's program. The others mean
/// the layout stage handed the writer a bad section list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// No sections at all
    Empty,

    /// The first section does not start at 'RAM_BASE'.
    BadStart { kind: SectionKind, base: u64 },

    /// A section base is not aligned as a multiple of 'SECTION_ALIGN'
    Misaligned { kind: SectionKind, base: u64 },

    /// Sections are not in the required order or a kind appear twice
    /// .text < .rodata < .data < .bss
    OutOfOrder {
        prev: SectionKind,
        next: SectionKind,
    },

    /// A section does not start right after the previous one
    /// (previous end rounded up to SECTION_ALIGN)
    BadPlacement {
        kind: SectionKind,
        base: u64,
        expected: u64,
    },

    /// The image extends past the end of RAM.
    TooLarge { kind: SectionKind, end: u64 },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::Empty => write!(f, "internal error: image has no sections."),
            ImageError::BadStart { kind, base } => write!(
                f,
                "internal error: first section {} starts at {base:#x}, expected {RAM_BASE:#x}",
                kind.name(),
            ),
            ImageError::Misaligned { kind, base } => write!(
                f,
                "internal error: section {} starts at {base:#x}, not {SECTION_ALIGN:#x}-byte aligned",
                kind.name(),
            ),
            ImageError::OutOfOrder { prev, next } => write!(
                f,
                "internal error: section {} follows {}; expected order is .text, .rodata, .data, .bss",
                prev.name(),
                next.name(),
            ),
            Self::BadPlacement {
                kind,
                base,
                expected,
            } => write!(
                f,
                "internal error: section {} starts at {base:#x}, expected {expected:#x}",
                kind.name(),
            ),
            Self::TooLarge { kind, end } => write!(
                f,
                "program does not fit in RAM: section {} ends at {end:#x}, RAM ends at {RAM_END:#x}",
                kind.name(),
            ),
        }
    }
}

impl std::error::Error for ImageError {}

/// Rounds x up to a multiple of align (a power of two).
/// Callers keep 'x <= RAM_END', so this cannot overflow.
fn align_up(x: u64, align: u64) -> u64 {
    (x + align - 1) & !(align - 1)
}

/// End address of a section; saturates instead of overflowing so a huge
/// '.bss' is reported as 'TooLarge' instead of panicking.
fn end_of(s: &Section) -> u64 {
    s.base().saturating_add(s.size())
}

fn check_layout(sections: &[Section]) -> Result<(), ImageError> {
    let first = sections.first().ok_or(ImageError::Empty)?;
    if first.base() != RAM_BASE {
        return Err(ImageError::BadStart {
            kind: first.kind(),
            base: first.base(),
        });
    }

    let mut prev: Option<&Section> = None;
    for s in sections {
        if s.base() % SECTION_ALIGN != 0 {
            return Err(ImageError::Misaligned {
                kind: s.kind(),
                base: s.base(),
            });
        }
        if let Some(p) = prev {
            if s.kind() <= p.kind() {
                return Err(ImageError::OutOfOrder {
                    prev: p.kind(),
                    next: s.kind(),
                });
            }
            let expected = align_up(end_of(p), SECTION_ALIGN);
            if s.base() != expected {
                return Err(ImageError::BadPlacement {
                    kind: s.kind(),
                    base: s.base(),
                    expected,
                });
            }
        }
        if end_of(s) > RAM_END {
            return Err(ImageError::TooLarge {
                kind: s.kind(),
                end: end_of(s),
            });
        }
        prev = Some(s);
    }
    Ok(())
}

/// Builds the flat image: bytes from RAM_BASE to the end of the last
/// section, alignment gaps and '.bss' filled with zeros, length padded
/// to a multiple of 8.
pub fn build(sections: &[Section]) -> Result<Vec<u8>, ImageError> {
    check_layout(sections)?;

    let end = end_of(sections.last().unwrap());
    let len = align_up(end - RAM_BASE, 8) as usize;
    let mut buf = vec![0u8; len];

    for s in sections {
        if let Some(bytes) = s.bytes() {
            let off = (s.base() - RAM_BASE) as usize;
            buf[off..off + bytes.len()].copy_from_slice(bytes);
        }
    }
    Ok(buf)
}

/// Formats an image as $readmemh text: one 64-bit little-endian
/// word per line, 16 lowercase hex digits, no prefix, every line
/// endig in '\n'. Line n is the word at 'RAM_BASE + 8n'.
///
/// 'image' must come from ['build'], so its length is a multiple of 8.
pub fn to_hex(image: &[u8]) -> String {
    assert!(
        image.len().is_multiple_of(8),
        "image length {} is not a multiple of 8",
        image.len()
    );

    let mut out = String::with_capacity(image.len() / 8 * 17);
    for chunk in image.chunks_exact(8) {
        let word = u64::from_le_bytes(chunk.try_into().unwrap());
        writeln!(out, "{word:016x}").unwrap();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::section::RAM_SIZE;

    /// Instruction words to little-endian bytes, in address order.
    fn words_le(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn text(bytes: Vec<u8>) -> Section {
        Section::with_bytes(SectionKind::Text, RAM_BASE, bytes)
    }

    #[test]
    fn li_expansion_from_spec() {
        // li x1, #0xDEADBEEFCAFEBABE (spec, Pseudo-instruction expansions)
        let words = [0xBABE006C, 0xCAFE086D, 0xBEEF106D, 0xDEAD186D];
        let buf = build(&[text(words_le(&words))]).unwrap();
        assert_eq!(buf, words_le(&words));
    }

    #[test]
    fn odd_instruction_count_is_padded() {
        let buf = build(&[text(words_le(&[1, 2, 3]))]).unwrap();
        assert_eq!(buf.len(), 16);
        assert_eq!(&buf[12..], &[0, 0, 0, 0]);
    }

    #[test]
    fn alignment_gap_between_sections_is_zero() {
        let ro = Section::with_bytes(SectionKind::Rodata, RAM_BASE + 16, vec![0xAA; 3]);
        let buf = build(&[text(vec![0xFF; 12]), ro]).unwrap();
        assert_eq!(&buf[..12], &[0xFF; 12]);
        assert_eq!(&buf[12..16], &[0; 4]);
        assert_eq!(&buf[16..19], &[0xAA; 3]);
        assert_eq!(buf.len(), 24);
    }

    #[test]
    fn bss_at_end_is_zero() {
        let bss = Section::bss(RAM_BASE + 8, 16);
        let buf = build(&[text(vec![0xFF; 8]), bss]).unwrap();
        assert_eq!(buf.len(), 24);
        assert_eq!(&buf[8..], &[0; 16]);
    }

    #[test]
    fn length_is_multiple_of_8() {
        for n in 0..20 {
            let buf = build(&[text(vec![1; n])]).unwrap();
            assert_eq!(buf.len() % 8, 0, "n = {n}");
            assert!(buf.len() >= n);
        }
    }

    #[test]
    fn empty_is_error() {
        assert_eq!(build(&[]), Err(ImageError::Empty));
    }

    #[test]
    fn bad_start_is_error() {
        let s = Section::with_bytes(SectionKind::Text, RAM_BASE + 8, vec![0; 4]);
        assert!(matches!(build(&[s]), Err(ImageError::BadStart { .. })));
    }

    #[test]
    fn misaligned_is_error() {
        let ro = Section::with_bytes(SectionKind::Rodata, RAM_BASE + 12, vec![0; 4]);
        assert!(matches!(
            build(&[text(vec![0; 12]), ro]),
            Err(ImageError::Misaligned { .. })
        ));
    }

    #[test]
    fn out_of_order_is_error() {
        let data = Section::with_bytes(SectionKind::Data, RAM_BASE + 8, vec![0; 8]);
        let ro = Section::with_bytes(SectionKind::Rodata, RAM_BASE + 16, vec![0; 8]);
        assert!(matches!(
            build(&[text(vec![0; 8]), data, ro]),
            Err(ImageError::OutOfOrder {
                prev: SectionKind::Data,
                next: SectionKind::Rodata
            })
        ));
    }

    #[test]
    fn duplicate_kind_is_error() {
        let t2 = Section::with_bytes(SectionKind::Text, RAM_BASE + 8, vec![0; 8]);
        assert!(matches!(
            build(&[text(vec![0; 8]), t2]),
            Err(ImageError::OutOfOrder { .. })
        ));
    }

    #[test]
    fn gap_too_large_is_error() {
        let ro = Section::with_bytes(SectionKind::Rodata, RAM_BASE + 24, vec![0; 8]);
        assert_eq!(
            build(&[text(vec![0; 12]), ro]),
            Err(ImageError::BadPlacement {
                kind: SectionKind::Rodata,
                base: RAM_BASE + 24,
                expected: RAM_BASE + 16
            })
        );
    }

    #[test]
    fn exactly_256_mib_fits() {
        let bss = Section::bss(RAM_BASE + 8, RAM_SIZE - 8);
        assert_eq!(
            build(&[text(vec![0; 8]), bss]).unwrap().len() as u64,
            RAM_SIZE
        );
    }

    #[test]
    fn past_256_mib_is_error() {
        let bss = Section::bss(RAM_BASE + 8, RAM_SIZE);
        assert!(matches!(
            build(&[text(vec![0; 8]), bss]),
            Err(ImageError::TooLarge {
                kind: SectionKind::Bss,
                ..
            })
        ));
    }

    #[test]
    fn huge_bss_does_not_overflow() {
        let bss = Section::bss(RAM_BASE + 8, u64::MAX);
        assert!(matches!(
            build(&[text(vec![0; 8]), bss]),
            Err(ImageError::TooLarge { .. })
        ));
    }

    /// Parses `to_hex` output back into bytes, for round-trip tests.
    fn from_hex(text: &str) -> Vec<u8> {
        text.lines()
            .flat_map(|l| u64::from_str_radix(l, 16).unwrap().to_le_bytes())
            .collect()
    }

    #[test]
    fn hex_li_expansion_from_spec() {
        let words = [0xBABE006C, 0xCAFE086D, 0xBEEF106D, 0xDEAD186D];
        let buf = build(&[text(words_le(&words))]).unwrap();
        assert_eq!(to_hex(&buf), "cafe086dbabe006c\ndead186dbeef106d\n");
    }

    #[test]
    fn hex_padded_last_word() {
        let buf = build(&[text(words_le(&[0x11111111, 0x22222222, 0x33333333]))]).unwrap();
        assert_eq!(to_hex(&buf), "2222222211111111\n0000000033333333\n");
    }

    #[test]
    fn hex_byte_order_within_word() {
        // Byte at the lowest address is bits 7-0 of the word.
        let buf = build(&[text(vec![0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08])]).unwrap();
        assert_eq!(to_hex(&buf), "0807060504030201\n");
    }

    #[test]
    fn hex_format_rules() {
        let buf = build(&[text((0..=255).collect())]).unwrap();
        let hex = to_hex(&buf);
        assert!(hex.ends_with('\n'));
        for line in hex.lines() {
            assert_eq!(line.len(), 16);
            assert!(
                line.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            );
        }
        assert_eq!(hex.lines().count() * 8, buf.len());
    }

    #[test]
    fn hex_round_trip() {
        let ro = Section::with_bytes(SectionKind::Rodata, RAM_BASE + 16, vec![0xAB; 5]);
        let bss = Section::bss(RAM_BASE + 24, 40);
        let buf = build(&[text((1..=13).collect()), ro, bss]).unwrap();
        assert_eq!(from_hex(&to_hex(&buf)), buf);
    }

    #[test]
    fn hex_empty_image() {
        assert_eq!(to_hex(&[]), "");
    }

    #[test]
    #[should_panic]
    fn hex_rejects_unpadded_input() {
        to_hex(&[0; 5]);
    }
}
