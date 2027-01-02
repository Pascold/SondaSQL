//! Embeds the frontend, the icon and the version information.

fn main() {
    tauri_build::build();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        complete_version_info();
    }
}

/// Values of the Windows version information that `tauri-build` does not
/// set from `tauri.conf.json`.
const VERSION_INFO: [(&str, &str); 3] = [
    (
        "FileDescription",
        "SondaSQL - database client for MariaDB, MySQL, PostgreSQL, SQL Server and SQLite",
    ),
    ("InternalName", "sondasql"),
    ("OriginalFilename", "sondasql.exe"),
];

/// Adds [`VERSION_INFO`] to the resource script `tauri-build` wrote and
/// compiles it again to the same file, which `tauri-build` already linked.
fn complete_version_info() {
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set for build scripts");
    let script = std::path::Path::new(&out_dir).join("resource.rc");
    let text = std::fs::read_to_string(&script).expect("tauri-build writes resource.rc");
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| {
            !VERSION_INFO
                .iter()
                .any(|(key, _)| line.starts_with(&format!("VALUE \"{key}\",")))
        })
        .map(str::to_owned)
        .collect();
    let at = lines
        .iter()
        .position(|line| line.starts_with("VALUE \"ProductName\","))
        .expect("tauri-build sets ProductName");
    for (key, value) in VERSION_INFO.iter().rev() {
        lines.insert(at, format!("VALUE \"{key}\", \"{value}\""));
    }
    std::fs::write(&script, lines.join("\n") + "\n").expect("cannot write resource.rc");
    // No binaries named: the resource is linked by `tauri-build` already.
    embed_resource::compile_for(&script, std::iter::empty::<&str>(), embed_resource::NONE)
        .manifest_required()
        .expect("cannot embed the Windows version information");
}
