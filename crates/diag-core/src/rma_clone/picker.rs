use diag_model::RmaPathKind;
use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::*,
    },
    core::{init_sta, w},
};

pub(super) fn pick(kind: RmaPathKind) -> io::Result<Option<PathBuf>> {
    let _sta = init_sta().map_err(io::Error::other)?;
    let cls = if kind == RmaPathKind::SaveWim {
        &FileSaveDialog
    } else {
        &FileOpenDialog
    };
    // SAFETY: this worker owns a COM apartment until after the dialog drops.
    let d: IFileDialog =
        unsafe { CoCreateInstance(cls, None, CLSCTX_INPROC_SERVER) }.map_err(io::Error::other)?;
    let flags = FOS_FORCEFILESYSTEM
        | FOS_NOCHANGEDIR
        | FOS_DONTADDTORECENT
        | FOS_NODEREFERENCELINKS
        | FOS_PATHMUSTEXIST
        | FOS_NOTESTFILECREATE
        | match kind {
            RmaPathKind::ScratchDir => FOS_PICKFOLDERS,
            RmaPathKind::SourceWim => FOS_FILEMUSTEXIST,
            RmaPathKind::SaveWim => FOS_OVERWRITEPROMPT,
        };
    // SAFETY: valid interface and flags. No file is opened for writing.
    unsafe { d.SetOptions(flags) }.map_err(io::Error::other)?;
    if kind != RmaPathKind::ScratchDir {
        // SAFETY: constant terminated extension.
        unsafe { d.SetDefaultExtension(w!("wim")) }.map_err(io::Error::other)?;
    }
    // SAFETY: borrowed modal interface on the initializing thread.
    if let Err(e) = unsafe { d.Show(None) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(None);
        }
        return Err(io::Error::other(e));
    }
    // SAFETY: user accepted the dialog and the returned object is owned.
    let item = unsafe { d.GetResult() }.map_err(io::Error::other)?;
    // SAFETY: SIGDN_FILESYSPATH returns a task-allocated terminated string.
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.map_err(io::Error::other)?;
    // SAFETY: copy before releasing the COM allocation.
    let path = PathBuf::from(OsString::from_wide(unsafe { name.as_wide() }));
    // SAFETY: exactly one release of the allocation returned above.
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    if kind != RmaPathKind::ScratchDir
        && !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("wim"))
    {
        return Err(io::Error::other("RMA: 請選擇 .wim 檔案"));
    }
    Ok(Some(path))
}
