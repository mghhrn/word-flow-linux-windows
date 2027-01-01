//! Which parts of the clipboard can be copied and put back.

/// Windows' numbers for the formats that need care.
pub const TEXT: u32 = 13; // CF_UNICODETEXT
const BITMAP: u32 = 2;
const METAFILE: u32 = 3;
const DIB: u32 = 8;
const PALETTE: u32 = 9;
const ENHANCED_METAFILE: u32 = 14;
const DIB_V5: u32 = 17;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Care {
    /// A block of memory.
    Bytes,
    EnhancedMetafile,
    /// Windows makes it again from another format that is kept.
    Skip,
    /// Belongs to the app that copied it. Nobody else can copy it.
    Impossible,
}

pub fn care(format: u32, all: &[u32]) -> Care {
    let has = |other| all.contains(&other);
    match format {
        BITMAP | PALETTE if has(DIB) || has(DIB_V5) => Care::Skip,
        METAFILE if has(ENHANCED_METAFILE) => Care::Skip,
        ENHANCED_METAFILE => Care::EnhancedMetafile,
        BITMAP | PALETTE | METAFILE => Care::Impossible,
        // Drawn by the app itself, for its own viewer, or private to it.
        0x80 | 0x82 | 0x83 | 0x8E | 0x200..=0x3FF => Care::Impossible,
        _ => Care::Bytes,
    }
}

/// Names that say something by being there. Their contents may be empty.
pub fn is_marker(name: &str) -> bool {
    ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"].contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_kept_as_plain_bytes() {
        let all = [BITMAP, DIB, DIB_V5, PALETTE];
        assert_eq!(all.map(|format| care(format, &all)), [Care::Skip, Care::Bytes, Care::Bytes, Care::Skip]);
        assert_eq!(care(BITMAP, &[BITMAP]), Care::Impossible);
    }

    #[test]
    fn what_cannot_be_copied_is_noticed() {
        assert_eq!(care(0x80, &[0x80]), Care::Impossible);
        assert_eq!(care(0x201, &[0x201, TEXT]), Care::Impossible);
        assert_eq!(care(METAFILE, &[METAFILE]), Care::Impossible);
        assert_eq!(care(METAFILE, &[METAFILE, ENHANCED_METAFILE]), Care::Skip);
        // Text, a list of files, and a format with a name.
        for format in [TEXT, 15, 0xC0FE] {
            assert_eq!(care(format, &[format]), Care::Bytes);
        }
    }
}
