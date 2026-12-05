//! ini.rs reads and edits INI files while keeping everything it does not
//! change: same order, same comments, same encoding, same line endings. Natro
//! Macro stores its settings in `nm_config.ini`, and `natro.rs` uses this
//! file to show those settings in Queenbee and to save the values you edit.
//!
//! ```text
//! [Section]
//! key=value
//! ```
//!
//! The file is kept as a list of lines. Section headers and `key=value`
//! entries are understood; everything else is stored as written. Saving
//! rebuilds the text from that list, so the values changed with
//! `IniFile::set` are the only real differences from the original bytes.
//! The exceptions are spaces around section names and keys, which are
//! dropped, and a missing line ending after the last line, which is added.
//! Keys are never added or removed: the macro decides which settings exist.

/// Text encoding of the file, detected from its byte order mark and used
/// again when saving. `Utf8` has no mark, `Utf8Bom` starts with EF BB BF, and
/// `Utf16Le` starts with FF FE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
}

/// One line of the file, in the form needed to write it back.
#[derive(Debug, Clone)]
enum Line {
    /// A `[name]` header; the name is stored without the brackets and the
    /// spaces around it.
    Section(String),
    /// A `key=value` line. The key is trimmed; the value is kept exactly as
    /// written after the first `=`, spaces included.
    Entry {
        key: String,
        value: String,
    },
    /// Comment, blank line, or anything we don't understand: kept as-is.
    Other(String),
}

/// An INI file loaded in memory, ready to be read, edited and saved.
#[derive(Debug, Clone)]
pub struct IniFile {
    lines: Vec<Line>, // every line of the file, in order
    encoding: Encoding, // encoding to use again in `to_bytes`
    newline: &'static str, // "\r\n" if the file had any, otherwise "\n"
}

/// A setting as shown in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub section: String, // section name, empty before the first header
    pub key: String, // name on the left of `=`
    pub value: String, // text on the right of `=`
}

impl IniFile {
    /// Reads INI bytes, guessing the encoding from the BOM. This never fails:
    /// invalid text is decoded with replacement characters, and lines that
    /// are neither sections nor entries are kept as they are.
    ///
    /// The file uses "\r\n" when it contains it anywhere, otherwise "\n". A
    /// file with mixed line endings is saved with "\r\n" everywhere, and a
    /// file whose last line has no line ending gets one when saved.
    ///
    /// Section names and keys are trimmed, so `[ Gather ]` is saved back as
    /// `[Gather]` and `key = value` as `key= value`. Lines starting with `;`
    /// or `#` are comments even when they contain `=`.
    pub fn parse(bytes: &[u8]) -> Self {
        // The byte order mark decides the encoding, and `to_bytes` writes the
        // same mark again so the macro still reads the file the same way.
        // Lossy decoding keeps a damaged file editable instead of refusing it.
        let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
            // Two bytes per UTF-16 unit; a lone byte left at the end of a
            // damaged file is dropped.
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .collect();
            (String::from_utf16_lossy(&units), Encoding::Utf16Le)
        } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            (
                String::from_utf8_lossy(rest).into_owned(),
                Encoding::Utf8Bom,
            )
        } else {
            (String::from_utf8_lossy(bytes).into_owned(), Encoding::Utf8)
        };
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };

        let lines = text
            .lines()
            .map(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    Line::Section(trimmed[1..trimmed.len() - 1].trim().to_owned())
                } else if trimmed.starts_with(';') || trimmed.starts_with('#') {
                    Line::Other(line.to_owned())
                } else if let Some((key, value)) = line.split_once('=') {
                    Line::Entry {
                        key: key.trim().to_owned(),
                        value: value.to_owned(),
                    }
                } else {
                    Line::Other(line.to_owned())
                }
            })
            .collect();
        Self {
            lines,
            encoding,
            newline,
        }
    }

    /// Returns every `key=value`, in file order, with its section. Entries
    /// written before the first section header get an empty section name.
    pub fn settings(&self) -> Vec<Setting> {
        let mut section = String::new();
        let mut settings = Vec::new();
        for line in &self.lines {
            match line {
                Line::Section(name) => section = name.clone(),
                Line::Entry { key, value } => settings.push(Setting {
                    section: section.clone(),
                    key: key.clone(),
                    value: value.clone(),
                }),
                Line::Other(_) => {}
            }
        }
        settings
    }

    /// Changes a value in memory. Returns `false` if the key doesn't exist (we
    /// never add keys: the macro decides which ones it has). `natro.rs` counts
    /// the `true` results to know whether the file needs saving.
    ///
    /// Section and key names match without regard to ASCII case. When the
    /// same key appears twice in a section, only the first one changes.
    pub fn set(&mut self, section: &str, key: &str, new_value: &str) -> bool {
        let mut current = String::new();
        for line in &mut self.lines {
            match line {
                Line::Section(name) => current = name.clone(),
                Line::Entry { key: k, value }
                    if current.eq_ignore_ascii_case(section) && k.eq_ignore_ascii_case(key) =>
                {
                    // INI values can't span lines: a line break in the new
                    // value would start a new line that the macro reads as
                    // another entry, so it becomes a space.
                    *value = new_value.replace(['\r', '\n'], " ");
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// Returns the file's bytes, in its original encoding and with its
    /// original byte order mark and line ending. The caller writes them to
    /// disk; `natro.rs` writes a temporary file and renames it.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut text = String::new();
        for line in &self.lines {
            match line {
                Line::Section(name) => text.push_str(&format!("[{name}]")),
                Line::Entry { key, value } => text.push_str(&format!("{key}={value}")),
                Line::Other(raw) => text.push_str(raw),
            }
            text.push_str(self.newline);
        }
        match self.encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
            Encoding::Utf16Le => [0xFF, 0xFE]
                .into_iter()
                .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small Natro-like file with a comment, two sections, a blank line and
    /// Windows line endings, shared by the tests below.
    const SAMPLE: &str = "; Natro settings\r\n[Settings]\r\nGuiTheme=MacLion3\r\nAlwaysOnTop=0\r\n\r\n[Gather]\r\nFieldName1=Sunflower\r\n";

    /// Parses the sample and writes it back without changes. The bytes must
    /// be identical, so opening the editor and saving nothing never alters
    /// the comments, blank lines or line endings of the macro's file.
    #[test]
    fn unchanged_file_is_written_back_identically() {
        let ini = IniFile::parse(SAMPLE.as_bytes());
        assert_eq!(ini.to_bytes(), SAMPLE.as_bytes());
    }

    /// Changes one value using names in a different case and tries a key that
    /// does not exist. Only the known value may change, the unknown key must
    /// be refused, and settings must keep their sections.
    #[test]
    fn changing_a_value_keeps_everything_else() {
        let mut ini = IniFile::parse(SAMPLE.as_bytes());
        assert!(ini.set("gather", "fieldname1", "Pine Tree"));
        assert!(!ini.set("Gather", "Unknown", "1"));
        let text = String::from_utf8(ini.to_bytes()).unwrap();
        assert_eq!(text, SAMPLE.replace("Sunflower", "Pine Tree"));
        assert_eq!(ini.settings()[2].section, "Gather");
    }

    /// Reads the sample saved as UTF-16 with a byte order mark, changes a
    /// value and saves it. The result must still start with the UTF-16 mark
    /// and parse back with the new value.
    #[test]
    fn utf16_files_stay_utf16() {
        let bytes: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(SAMPLE.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let mut ini = IniFile::parse(&bytes);
        assert_eq!(ini.settings().len(), 3);
        ini.set("Settings", "AlwaysOnTop", "1");
        let out = ini.to_bytes();
        assert_eq!(&out[..2], &[0xFF, 0xFE]);
        assert_eq!(IniFile::parse(&out).settings()[1].value, "1");
    }
}
