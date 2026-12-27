//! The relation diagram: where its tables go, and saving it as a picture.

use serde::Deserialize;
use sondasql_core::diagram::{self, Point, Size};
use sondasql_core::{export, from_hex};
use tauri::AppHandle;

/// The top left corner of every box; see [`diagram::layout`].
#[tauri::command]
pub async fn diagram_layout(boxes: Vec<Size>, links: Vec<(usize, usize)>) -> Vec<Point> {
    diagram::layout(&boxes, &links)
}

/// A drawn diagram.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Picture {
    Svg(String),
    /// The bytes of the file as hexadecimal digits.
    Png(String),
}

impl Picture {
    fn file(self) -> Result<(&'static str, Vec<u8>), String> {
        match self {
            Self::Svg(text) => {
                let declared = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{text}\n");
                Ok(("svg", declared.into_bytes()))
            }
            Self::Png(digits) => Ok(("png", from_hex(&digits)?)),
        }
    }
}

/// Asks where to save a picture of the diagram and writes it. Returns the
/// path, or `None` when the user cancelled.
#[tauri::command]
pub async fn save_diagram(
    app: AppHandle,
    name: String,
    picture: Picture,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (extension, bytes) = picture.file()?;
    let Some(path) = app
        .dialog()
        .file()
        .set_file_name(export::safe_file_name(&name, extension))
        .add_filter(extension.to_ascii_uppercase(), &[extension])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    export::write_file(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_from_the_web_view() {
        let picture = |json| serde_json::from_str::<Picture>(json).unwrap().file();
        assert_eq!(
            picture(r#"{"png":"89504e47"}"#),
            Ok(("png", b"\x89PNG".to_vec()))
        );
        assert!(picture(r#"{"png":"8"}"#).is_err());
        let (extension, bytes) = picture(r#"{"svg":"<svg>ż</svg>"}"#).unwrap();
        assert_eq!(extension, "svg");
        assert!(String::from_utf8(bytes)
            .unwrap()
            .ends_with("<svg>ż</svg>\n"));
    }
}
