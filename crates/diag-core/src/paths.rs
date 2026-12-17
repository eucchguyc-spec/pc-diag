use std::{
    env, fs,
    io::{self, BufWriter, Write},
    path::{Component, Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

/// Directories are created only when an output is requested.
#[derive(Clone, Debug)]
pub struct PortablePaths {
    base: PathBuf,
    config: PathBuf,
    snapshots: PathBuf,
    scans: PathBuf,
    sessions: PathBuf,
}

fn invalid_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "PortablePath")
}

fn dos_device(name: &str) -> bool {
    // The Win32 DOS device namespace applies even when an extension is
    // present. Canonicalized output parents can otherwise hide the issue
    // until Explorer or a non-verbatim path tries to read the result.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn package_payload(relative: &Path) -> bool {
    let mut parts = relative.components().filter_map(|p| match p {
        Component::Normal(name) => Some(name),
        _ => None,
    });
    let Some(top) = parts.next() else {
        return false;
    };
    if ["config.toml", "diag-cli.exe", "diag-ui.exe"]
        .iter()
        .any(|name| top.eq_ignore_ascii_case(name))
    {
        return true;
    }
    #[cfg(windows)]
    if top.eq_ignore_ascii_case("drivers")
        && parts
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("pawnio"))
        && let Some(file) = parts.next()
    {
        return diag_platform::kernel_sensors::PORTABLE_FILES
            .iter()
            .any(|name| file.eq_ignore_ascii_case(name));
    }
    false
}

fn in_app_data(path: &Path) -> bool {
    // Include redirected profile folders that don't have an AppData component.
    path.ancestors().any(|dir| {
        dir.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("AppData"))
    }) || ["APPDATA", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(env::var_os)
        .filter_map(|p| fs::canonicalize(p).ok())
        .any(|p| path.starts_with(p))
}

impl PortablePaths {
    pub fn current() -> io::Result<Self> {
        Ok(Self::new(
            env::current_exe()?.parent().ok_or_else(invalid_path)?,
        ))
    }

    pub fn new(base: impl Into<PathBuf>) -> Self {
        let base = base.into();
        let data = base.join("data");
        Self {
            config: base.join("config.toml"),
            snapshots: data.join("snapshots"),
            sessions: data.join("sessions"),
            scans: data.join("scans"),
            base,
        }
    }

    pub fn base(&self) -> &Path {
        &self.base
    }
    pub fn config(&self) -> &Path {
        &self.config
    }
    pub fn snapshots(&self) -> &Path {
        &self.snapshots
    }
    pub fn sessions(&self) -> &Path {
        &self.sessions
    }
    pub fn scans(&self) -> &Path {
        &self.scans
    }

    pub(crate) fn checked_root(&self) -> io::Result<PathBuf> {
        let root = fs::canonicalize(&self.base)?;
        if in_app_data(&root) {
            return Err(invalid_path());
        }
        Ok(root)
    }

    fn ensure_directory(root: &Path, relative: &Path) -> io::Result<PathBuf> {
        let mut parent = root.to_owned();
        for part in relative.components() {
            let name = match part {
                Component::Normal(name) => name,
                Component::CurDir => continue,
                _ => return Err(invalid_path()),
            };
            let next = parent.join(name);
            match fs::create_dir(&next) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
                Err(err) => return Err(err),
            }
            // Resolve each junction before creating anything beneath it.
            parent = fs::canonicalize(next)?;
            if !parent.is_dir() || !parent.starts_with(root) || in_app_data(&parent) {
                return Err(invalid_path());
            }
        }
        Ok(parent)
    }

    #[cfg(windows)]
    pub(crate) fn prepare_scans(&self) -> io::Result<PathBuf> {
        Self::ensure_directory(&self.checked_root()?, Path::new("data/scans"))
    }

    pub fn output_path(&self, path: &Path) -> io::Result<PathBuf> {
        let root = self.checked_root()?;
        let relative = if path.is_absolute() {
            // A path returned by a previous call may have a Windows verbatim
            // prefix because every output parent is canonicalized.
            path.strip_prefix(&self.base)
                .or_else(|_| path.strip_prefix(&root))
                .map_err(|_| invalid_path())?
        } else {
            path
        };
        // Validate the entire relative name before creating directories.
        if package_payload(relative)
            || relative.components().any(|part| match part {
                Component::Normal(name) => {
                    let text = name.to_string_lossy();
                    text.contains([':', '*', '?', '<', '>', '|', '"'])
                        || text.chars().any(char::is_control)
                        || text.ends_with([' ', '.'])
                        || name.eq_ignore_ascii_case("AppData")
                        || dos_device(&text)
                }
                Component::CurDir => false,
                _ => true,
            })
        {
            return Err(invalid_path());
        }
        let name = relative.file_name().ok_or_else(invalid_path)?;
        let parent = Self::ensure_directory(&root, relative.parent().ok_or_else(invalid_path)?)?;
        // Re-check after resolving junctions. A directory alias can lead back
        // to the app root or to the verified driver kit.
        let output = parent.join(name);
        if package_payload(output.strip_prefix(&root).map_err(|_| invalid_path())?) {
            return Err(invalid_path());
        }
        Ok(output)
    }

    pub fn save<E: From<io::Error>>(
        &self,
        path: &Path,
        render: impl FnOnce(&mut dyn Write) -> Result<(), E>,
    ) -> Result<(), E> {
        self.publish(self.output_path(path)?, render)
    }

    pub(crate) fn save_settings(&self, text: &str) -> io::Result<()> {
        self.publish(self.checked_root()?.join("config.toml"), |out| {
            out.write_all(text.as_bytes())
        })
    }

    fn publish<E: From<io::Error>>(
        &self,
        output: PathBuf,
        render: impl FnOnce(&mut dyn Write) -> Result<(), E>,
    ) -> Result<(), E> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A distinct sibling per writer avoids truncating an existing file
        // (including a hard link) and permits parallel snapshot exports.
        let (mut temp, file) = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = output.with_file_name(format!(".diag-{}-{id}.tmp", process::id()));
            if temp == output {
                continue;
            }
            match fs::File::create_new(&temp) {
                Ok(file) => {
                    break (
                        TemporaryFile {
                            path: temp,
                            published: false,
                        },
                        file,
                    );
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err.into()),
            }
        };
        let mut writer = BufWriter::new(file);
        render(&mut writer)?;
        writer.flush()?;
        // Detect a late media / write-back failure before replacing the old
        // report or settings, including when running from removable storage.
        writer.get_ref().sync_all()?;
        drop(writer);
        fs::rename(&temp.path, &output)?;
        temp.published = true;
        Ok(())
    }
}

struct TemporaryFile {
    path: PathBuf,
    published: bool,
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_parent_traversal_and_profile_paths() {
        let paths = PortablePaths::current().unwrap();
        for path in [
            "../file",
            "data/../file",
            "AppData/Roaming/file",
            "x:foo",
            "./CONFIG.toml",
            "config.toml:alternate",
            "name. ",
            "./diag-UI.exe",
            "diag-CLI.exe",
            "config.toml/report.json",
            "data/nul.json",
            "data/AUX .txt",
            "data/PRN/test.json",
            "data/con",
            "data/Com1.txt",
            "data/lpt².log",
            "data/control\n.json",
            "",
        ] {
            assert_eq!(
                paths.output_path(Path::new(path)).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{path}"
            );
        }
    }

    #[test]
    fn package_payload_validation_is_scoped_to_actual_program_locations() {
        assert!(package_payload(Path::new("./DIAG-ui.exe")));
        assert!(!package_payload(Path::new("data/diag-ui.exe")));
        assert!(!package_payload(Path::new("data/config.toml")));
        assert!(!dos_device("connect.json"));
        assert!(!dos_device("com10.txt"));
        assert!(!dos_device("lpt1-preview.txt"));
        #[cfg(windows)]
        for name in diag_platform::kernel_sensors::PORTABLE_FILES {
            let relative = Path::new("Drivers/PAWNIO").join(name);
            assert!(package_payload(&relative));
            assert!(!package_payload(&Path::new("data").join(&relative)));
        }
    }

    #[test]
    fn failed_render_leaves_the_previous_capture_intact() {
        let paths = PortablePaths::current().unwrap();
        let path = format!("core-test-{}/capture.json", process::id());
        let path = Path::new(&path);
        let resolved = paths.output_path(path).unwrap();
        paths
            .save(&resolved, |out| out.write_all(b"first"))
            .unwrap();
        let failed = paths.save::<io::Error>(path, |out| {
            out.write_all(b"partial")?;
            Err(invalid_path())
        });
        assert!(failed.is_err());
        let file = paths.base().join(path);
        assert_eq!(fs::read(&file).unwrap(), b"first");
        fs::remove_file(&file).unwrap();
        fs::remove_dir(file.parent().unwrap()).unwrap();
    }
}
