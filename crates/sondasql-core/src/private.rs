//! Files only the user's own account may read. The data folder holds the
//! statements run, open editors, addresses and logs, so on Linux and macOS
//! other accounts of the computer get no access. On Windows the folder of
//! the user is closed to them already.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::path::Path;

use crate::paths::AppPaths;

/// Options that give a file they create to its owner only. A file that
/// exists keeps its permissions.
pub fn options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Makes a folder and the missing ones above it, for the owner only.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Takes the file `path` away from other accounts.
pub fn restrict(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Creates the file `new`, which is to take the place of `old`: with the
/// permissions of `old` if that exists, or a file its user closed to others
/// would be open again once saved.
pub fn create_like(new: &Path, old: &Path) -> io::Result<File> {
    #[cfg(unix)]
    if let Ok(old) = std::fs::metadata(old) {
        let file = options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(new)?;
        // Some file systems, such as FAT, have no permissions to set.
        let _ = file.set_permissions(old.permissions());
        return Ok(file);
    }
    #[cfg(not(unix))]
    let _ = old;
    File::create(new)
}

/// Closes the files that earlier versions left open to other accounts and
/// starts the program log anew.
pub fn open_log(paths: &AppPaths) -> io::Result<File> {
    create_dir_all(paths.base())?;
    if cfg!(unix) {
        for path in files(paths) {
            // One that cannot be changed does not stop the program.
            let _ = restrict(&path);
        }
    }
    options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(paths.log_file())
}

/// What SondaSQL wrote into its data folder so far.
fn files(paths: &AppPaths) -> Vec<std::path::PathBuf> {
    let config = paths.config_file();
    let logs = std::fs::read_dir(paths.query_logs());
    let logs = logs.into_iter().flatten().flatten().map(|e| e.path());
    [
        config.with_extension("toml.bak"),
        config,
        paths.editors_file(),
        paths.favorites_file(),
        paths.history_file(),
        paths.log_file(),
        paths.window_file(),
    ]
    .into_iter()
    .chain(logs.filter(|p| p.extension().is_some_and(|e| e == "sql")))
    .filter(|p| p.is_file())
    .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn open_to_all(path: &Path) {
        std::fs::write(path, "x").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    #[test]
    fn new_files_belong_to_their_owner() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("new").join("SondaSQL"));
        let mut log = open_log(&paths).unwrap();
        log.write_all(b"started").unwrap();
        assert_eq!(mode(paths.base()), 0o700);
        assert_eq!(mode(&paths.log_file()), 0o600);

        crate::config::write_private(&paths.config_file(), b"a = 1").unwrap();
        assert_eq!(mode(&paths.config_file()), 0o600);
        let backup = crate::config::back_up(&paths.config_file()).unwrap();
        assert_eq!(mode(&backup), 0o600);

        let query_log = crate::log::QueryLog {
            path: paths.query_logs().join("a.sql").display().to_string(),
            ddl: true,
            ..Default::default()
        };
        query_log.write("CREATE TABLE t (x int)", crate::sql::SqlSyntax::MySql);
        assert_eq!(mode(&paths.query_logs()), 0o700);
        assert_eq!(mode(&paths.query_logs().join("a.sql")), 0o600);
    }

    #[test]
    fn files_of_earlier_versions_are_closed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path());
        std::fs::create_dir(paths.query_logs()).unwrap();
        let known = [
            paths.config_file(),
            paths.config_file().with_extension("toml.bak"),
            paths.editors_file(),
            paths.favorites_file(),
            paths.history_file(),
            paths.log_file(),
            paths.window_file(),
            paths.query_logs().join("shop.sql"),
        ];
        // Not one of SondaSQL's.
        let other = dir.path().join("notes.txt");
        known.iter().for_each(|p| open_to_all(p));
        open_to_all(&other);
        open_log(&paths).unwrap();
        for path in &known {
            assert_eq!(mode(path), 0o600, "{}", path.display());
        }
        assert_eq!(mode(&other), 0o644);
        assert_eq!(std::fs::read(paths.history_file()).unwrap(), b"x");
    }

    #[test]
    fn a_saved_file_keeps_its_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.sql");
        for wanted in [0o600, 0o640, 0o664, 0o755] {
            open_to_all(&path);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(wanted)).unwrap();
            crate::config::write_atomic(&path, b"SELECT 2;").unwrap();
            assert_eq!(mode(&path), wanted);
            assert_eq!(std::fs::read(&path).unwrap(), b"SELECT 2;");
        }
        // A new one is like any other new file.
        let (new, plain) = (dir.path().join("new.sql"), dir.path().join("plain"));
        crate::config::write_atomic(&new, b"SELECT 1;").unwrap();
        File::create(&plain).unwrap();
        assert_eq!(mode(&new), mode(&plain));
    }

    #[test]
    fn a_query_log_of_the_user_keeps_its_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.sql");
        open_to_all(&path);
        let query_log = crate::log::QueryLog {
            path: path.display().to_string(),
            ddl: true,
            ..Default::default()
        };
        query_log.write("CREATE TABLE t (x int)", crate::sql::SqlSyntax::MySql);
        assert_eq!(mode(&path), 0o644);
    }
}
