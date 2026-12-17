use super::*;
use std::{fs::File, os::windows::fs::OpenOptionsExt};

#[test]
fn filenames_never_create_subdirectories() {
    assert_eq!(
        view_name("Microsoft-Windows-Kernel-PnP/Configuration", 135),
        "jump_Microsoft-Windows-Kernel-PnP_Configuration_135.evtx"
    );
    assert!(is_view("jump_Windows_PowerShell_42.evtx"));
    assert!(is_view("jump_System.view1_7213.evtx"));
    assert!(is_view("jump_System.view19_7213.evtx"));
    for name in [
        "notes.evtx",
        "jump_a_1.evtx.bak",
        "jump_1.evtx",
        "jump_a_x.evtx",
        "jump__3.evtx",
        "jump_a_+3.evtx",
        "jump_System.view0_7213.evtx",
        "jump_System.view01_7213.evtx",
        "jump_System.view+1_7213.evtx",
        "jump_System.view20_7213.evtx",
        "jump_System.view1.view2_7213.evtx",
        "jump_.view1_7213.evtx",
        "jump_System.private_7213.evtx",
    ] {
        assert!(!is_view(name));
    }
}

fn test_directory(case: &str) -> io::Result<PathBuf> {
    let dir = env::current_exe()?.with_file_name(format!(
        "evtx-test-{case}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    Ok(dir)
}

#[test]
fn locked_views_expiry_cap_and_unrelated_files() -> io::Result<()> {
    let dir = test_directory("expiry")?;
    let now = SystemTime::now();
    let file = |id| dir.join(view_name("System", id));
    let unrelated = dir.join("private.evtx");
    File::create(&unrelated)?.set_modified(now - 2 * LIFETIME)?;
    for id in 1..=22 {
        File::create(file(id))?.set_modified(now - Duration::from_secs(id * 20))?;
    }
    prune(&dir, now);
    assert!(file(19).is_file() && !file(20).exists());
    assert_eq!(fs::read_dir(&dir)?.count(), MAX_VIEWS); // 19 views and private.evtx
    File::open(&unrelated)?.metadata()?;
    let locked = File::options().write(true).share_mode(0).open(file(1))?;
    locked.set_modified(now - 2 * LIFETIME)?;
    File::options()
        .write(true)
        .open(file(3))?
        .set_modified(now - 2 * LIFETIME)?;
    let retry = prepare(&dir, &view_name("System", 1))?;
    assert_eq!(retry, dir.join("jump_System.view1_1.evtx"));
    assert!(!retry.exists());
    File::create(&retry)?;
    assert_eq!(prepare(&dir, &view_name("System", 2))?, file(2));
    assert!(file(1).exists() && !file(2).exists() && !file(3).exists());
    drop(locked);
    prune(&dir, now + 2 * LIFETIME);
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    fs::remove_file(unrelated)?;
    fs::remove_dir(dir)
}

#[test]
fn repeated_locked_views_are_bounded_and_release_restores_normal_name() -> io::Result<()> {
    let dir = test_directory("locked")?;
    let name = view_name("System", 7213);
    let base = dir.join(&name);
    let unrelated = dir.join("jump_System.view01_7213.evtx");
    File::create(&unrelated)?.set_modified(SystemTime::now() - 2 * LIFETIME)?;
    let mut locks = Vec::new();
    for slot in 0..MAX_VIEWS {
        let next = prepare(&dir, &name)?;
        let expected = if slot == 0 {
            base.clone()
        } else {
            dir.join(format!("jump_System.view{slot}_7213.evtx"))
        };
        assert_eq!(next, expected);
        locks.push(
            File::options()
                .create_new(true)
                .write(true)
                .share_mode(0)
                .open(next)?,
        );
    }
    assert!(locked(&prepare(&dir, &name).unwrap_err()));
    assert_eq!(fs::read_dir(&dir)?.count(), MAX_VIEWS + 1);
    drop(locks.remove(1));
    let retry = prepare(&dir, &name)?;
    assert_eq!(retry, dir.join("jump_System.view1_7213.evtx"));
    assert!(!retry.exists());
    drop(locks);
    assert_eq!(prepare(&dir, &name)?, base);
    assert!(!base.exists());
    prune(&dir, SystemTime::now() + 2 * LIFETIME);
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    fs::remove_file(unrelated)?;
    fs::remove_dir(dir)
}

#[test]
fn access_errors_and_unsafe_names_never_try_other_slots() -> io::Result<()> {
    assert!(!locked(&io::Error::from_raw_os_error(5)));
    assert!(!locked(&io::ErrorKind::PermissionDenied.into()));
    for code in [
        ERROR_SHARING_VIOLATION,
        ERROR_LOCK_VIOLATION,
        ERROR_USER_MAPPED_FILE,
    ] {
        assert!(locked(&io::Error::from_raw_os_error(code.0 as i32)));
    }
    let dir = test_directory("validation")?;
    let name = view_name("System", 7213);
    fs::create_dir(dir.join(&name))?;
    let unrelated = dir.join("private.evtx");
    File::create(&unrelated)?;
    assert_eq!(
        prepare(&dir, &name).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    for bad in [
        "private.evtx",
        "../jump_System_7213.evtx",
        "jump_System.view1_7213.evtx",
    ] {
        assert_eq!(
            prepare(&dir, bad).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert_eq!(fs::read_dir(&dir)?.count(), 2);
    fs::remove_file(unrelated)?;
    fs::remove_dir(dir.join(name))?;
    fs::remove_dir(dir)
}
