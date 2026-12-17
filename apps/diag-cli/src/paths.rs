use crate::Error;
use diag_core::PortablePaths;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn output_path(base: &Path, path: &Path) -> Result<PathBuf, Error> {
    PortablePaths::new(base).output_path(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidInput {
            Error::Path
        } else {
            Error::Io(e)
        }
    })
}

pub(super) fn save(
    base: &Path,
    path: &Path,
    render: impl FnOnce(&mut dyn Write) -> Result<(), Error>,
) -> Result<(), Error> {
    PortablePaths::new(base)
        .save(path, render)
        .map_err(|err| match err {
            Error::Io(e) if e.kind() == std::io::ErrorKind::InvalidInput => Error::Path,
            e => e,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process};

    #[test]
    fn rejects_parent_traversal_and_profile_paths() {
        let base = env::current_dir().unwrap();
        for path in [
            "../file",
            "data/../file",
            "AppData/Roaming/file",
            "x:foo",
            "./CONFIG.toml",
            "",
        ] {
            assert!(
                matches!(output_path(&base, Path::new(path)), Err(Error::Path)),
                "{path}"
            );
        }
    }

    #[test]
    fn failed_render_leaves_the_previous_capture_intact() {
        let base = env::current_exe().unwrap().parent().unwrap().to_owned();
        let path = format!("test-{}/capture.json", process::id());
        let path = Path::new(&path);
        save(&base, path, |out| Ok(out.write_all(b"first")?)).unwrap();
        let failed = save(&base, path, |out| {
            out.write_all(b"partial")?;
            Err(Error::Path)
        });
        assert!(failed.is_err());
        assert_eq!(fs::read(base.join(path)).unwrap(), b"first");
        fs::remove_file(base.join(path)).unwrap();
        fs::remove_dir(base.join(path).parent().unwrap()).unwrap();
    }
}
