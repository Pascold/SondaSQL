//! SQL files opened in and saved from the query editor.
//!
//! The editor works with `\n` line ends and without a byte order mark; a
//! file keeps the line ends and the byte order mark it had when it is
//! saved again.

use std::path::Path;

/// Largest file the editor opens. Bigger scripts are dumps, which the
/// editor would only make slow.
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

const BOM: &str = "\u{feff}";

/// How a file was written, so saving it keeps that.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Format {
    /// Lines end with `\r\n`.
    pub crlf: bool,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
}

impl Format {
    /// The format of new files: `\r\n` on Windows, as other editors there
    /// write.
    pub fn native() -> Self {
        Self {
            crlf: cfg!(windows),
            bom: false,
        }
    }
}

/// Why a file could not be opened or saved.
#[derive(Debug, thiserror::Error)]
pub enum SqlFileError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the file has {0} bytes, more than {MAX_BYTES}")]
    TooLarge(u64),
    #[error("the file is not UTF-8 text")]
    NotText,
}

impl SqlFileError {
    /// The text key of the message, with `{file}`, `{size}` and `{error}`.
    pub fn text_key(&self, saving: bool) -> &'static str {
        match self {
            Self::Io(_) if saving => "file.write_failed",
            Self::Io(_) => "file.read_failed",
            Self::TooLarge(_) => "file.too_large",
            Self::NotText => "file.not_text",
        }
    }
}

/// The text of a file for the editor, and how it was written.
pub fn decode(bytes: &[u8]) -> Result<(String, Format), SqlFileError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SqlFileError::NotText)?;
    let (text, bom) = match text.strip_prefix(BOM) {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let crlf = text.contains("\r\n");
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    Ok((text, Format { crlf, bom }))
}

/// The bytes of the editor's `text` written in `format`.
pub fn encode(text: &str, format: Format) -> Vec<u8> {
    let mut out = String::with_capacity(text.len() + 3);
    if format.bom {
        out.push_str(BOM);
    }
    if format.crlf {
        // A `\r\n` already in the text is not doubled.
        out.push_str(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    } else {
        out.push_str(text);
    }
    out.into_bytes()
}

/// Reads a file for the editor.
pub fn read(path: &Path) -> Result<(String, Format), SqlFileError> {
    let size = std::fs::metadata(path)?.len();
    if size > MAX_BYTES {
        return Err(SqlFileError::TooLarge(size));
    }
    decode(&std::fs::read(path)?)
}

/// Saves the editor's text; a crash never leaves half a file behind.
pub fn write(path: &Path, text: &str, format: Format) -> Result<(), SqlFileError> {
    crate::config::write_atomic(path, &encode(text, format)).map_err(|error| match error {
        crate::config::ConfigError::Io { source, .. } => SqlFileError::Io(source),
        other => SqlFileError::Io(std::io::Error::other(other.to_string())),
    })
}

/// The name of a file without its folder, for a tab.
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ends_and_bom_are_kept() {
        let (text, format) = decode(b"\xEF\xBB\xBFSELECT 1;\r\nSELECT 2;\r\n").unwrap();
        assert_eq!(text, "SELECT 1;\nSELECT 2;\n");
        assert_eq!(
            format,
            Format {
                crlf: true,
                bom: true
            }
        );
        assert_eq!(
            encode(&text, format),
            b"\xEF\xBB\xBFSELECT 1;\r\nSELECT 2;\r\n"
        );

        let (text, format) = decode("SELECT 'zażółć';\n".as_bytes()).unwrap();
        assert_eq!(format, Format::default());
        assert_eq!(encode(&text, format), "SELECT 'zażółć';\n".as_bytes());
    }

    #[test]
    fn crlf_is_not_doubled() {
        let format = Format {
            crlf: true,
            bom: false,
        };
        assert_eq!(encode("a\r\nb\nc", format), b"a\r\nb\r\nc");
    }

    #[test]
    fn binary_files_are_refused() {
        assert!(matches!(
            decode(b"\xFF\xFE\x00S"),
            Err(SqlFileError::NotText)
        ));
    }

    #[test]
    fn files_are_read_and_written() {
        let dir = std::env::temp_dir().join(format!("sondasql-sqlfile-{}", std::process::id()));
        let path = dir.join("script.sql");
        let format = Format {
            crlf: true,
            bom: false,
        };
        write(&path, "SELECT 1;\n", format).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"SELECT 1;\r\n");
        assert_eq!(read(&path).unwrap(), ("SELECT 1;\n".to_owned(), format));
        assert_eq!(file_name(&path), "script.sql");
        let missing = read(&dir.join("missing.sql")).unwrap_err();
        assert_eq!(missing.text_key(false), "file.read_failed");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
