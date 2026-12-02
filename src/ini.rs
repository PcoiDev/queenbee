//! A tiny INI file editor that keeps the file as it was: same order, same
//! comments, same encoding, same line endings. Only the values you change
//! are rewritten. (Natro Macro stores its settings in `nm_config.ini`.)
//!
//! ```text
//! [Section]
//! key=value
//! ```

/// Text encoding of the file, kept when saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
}

/// One line of the file.
#[derive(Debug, Clone)]
enum Line {
    Section(String),
    Entry {
        key: String,
        value: String,
    },
    /// Comment, blank line, or anything we don't understand: kept as-is.
    Other(String),
}

#[derive(Debug, Clone)]
pub struct IniFile {
    lines: Vec<Line>,
    encoding: Encoding,
    newline: &'static str,
}

/// A setting as shown in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub section: String,
    pub key: String,
    pub value: String,
}

impl IniFile {
    /// Reads INI bytes, guessing the encoding from the BOM.
    pub fn parse(bytes: &[u8]) -> Self {
        let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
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

    /// Every `key=value`, in file order, with its section.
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

    /// Changes a value. Returns `false` if the key doesn't exist (we never
    /// add keys: the macro decides which ones it has).
    pub fn set(&mut self, section: &str, key: &str, new_value: &str) -> bool {
        let mut current = String::new();
        for line in &mut self.lines {
            match line {
                Line::Section(name) => current = name.clone(),
                Line::Entry { key: k, value }
                    if current.eq_ignore_ascii_case(section) && k.eq_ignore_ascii_case(key) =>
                {
                    // INI values can't span lines.
                    *value = new_value.replace(['\r', '\n'], " ");
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// The file's bytes, in its original encoding.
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

    const SAMPLE: &str = "; Natro settings\r\n[Settings]\r\nGuiTheme=MacLion3\r\nAlwaysOnTop=0\r\n\r\n[Gather]\r\nFieldName1=Sunflower\r\n";

    #[test]
    fn unchanged_file_is_written_back_identically() {
        let ini = IniFile::parse(SAMPLE.as_bytes());
        assert_eq!(ini.to_bytes(), SAMPLE.as_bytes());
    }

    #[test]
    fn changing_a_value_keeps_everything_else() {
        let mut ini = IniFile::parse(SAMPLE.as_bytes());
        assert!(ini.set("gather", "fieldname1", "Pine Tree"));
        assert!(!ini.set("Gather", "Unknown", "1"));
        let text = String::from_utf8(ini.to_bytes()).unwrap();
        assert_eq!(text, SAMPLE.replace("Sunflower", "Pine Tree"));
        assert_eq!(ini.settings()[2].section, "Gather");
    }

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
