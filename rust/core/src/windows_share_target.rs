//! What another app shared with Estuary through Windows' share dialog. Only the packaged app (the
//! MSIX) is listed there: Windows starts it anew for each share, with the content as the process's
//! activation, which lives in the other app until it's read.
use std::{
    ffi::{CStr, CString, c_char},
    fs,
    path::{Path, PathBuf},
    ptr, thread,
};
use windows::{
    ApplicationModel::{
        Activation::{ActivationKind, ShareTargetActivatedEventArgs},
        AppInstance,
        DataTransfer::{DataPackageView, StandardDataFormats},
    },
    Storage::{IStorageItem, StorageItemTypes},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{Interface, Result},
};

#[derive(Default, serde::Serialize)]
struct Shared {
    text: Option<String>,
    files: Vec<String>,
}

/// The share this process was started for, as JSON (`text`, `files`: paths), or null if it wasn't.
/// Files another app keeps only for the moment are copied into `keep_dir` first. To be freed with
/// [`estuary_windows_shared_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn estuary_windows_shared(keep_dir: *const c_char) -> *mut c_char {
    if keep_dir.is_null() {
        return ptr::null_mut();
    }
    let Ok(keep_dir) = (unsafe { CStr::from_ptr(keep_dir) }).to_str() else {
        return ptr::null_mut();
    };
    let keep_dir = PathBuf::from(keep_dir);
    // A thread of its own: waiting for the other app must not happen in a window's apartment.
    let shared = thread::spawn(move || {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
        let shared = receive(&keep_dir);
        unsafe { RoUninitialize() };
        shared.ok().flatten()
    })
    .join()
    .ok()
    .flatten();
    shared
        .and_then(|shared| serde_json::to_string(&shared).ok())
        .and_then(|json| CString::new(json).ok())
        .map_or(ptr::null_mut(), CString::into_raw)
}

/// Frees what [`estuary_windows_shared`] returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn estuary_windows_shared_free(json: *mut c_char) {
    if !json.is_null() {
        drop(unsafe { CString::from_raw(json) });
    }
}

fn receive(keep_dir: &Path) -> Result<Option<Shared>> {
    let args = AppInstance::GetActivatedEventArgs()?;
    if args.Kind()? != ActivationKind::ShareTarget {
        return Ok(None);
    }
    let operation = args
        .cast::<ShareTargetActivatedEventArgs>()?
        .ShareOperation()?;
    let _ = operation.ReportStarted();
    let data = operation.Data()?;
    let shared = Shared {
        text: text(&data),
        files: files(&data, keep_dir).unwrap_or_default(),
    };
    let _ = operation.ReportDataRetrieved();
    // The dialog closes, and the other app may take back what it shared.
    let _ = operation.ReportCompleted();
    Ok(Some(shared))
}

/// The text, and the link if it isn't in it (browsers share a page's title and address apart).
fn text(data: &DataPackageView) -> Option<String> {
    let text = (|| {
        data.Contains(&StandardDataFormats::Text()?)?
            .then(|| data.GetTextAsync()?.join())
            .transpose()
    })();
    let link = (|| {
        data.Contains(&StandardDataFormats::WebLink()?)?
            .then(|| data.GetWebLinkAsync()?.join()?.AbsoluteUri())
            .transpose()
    })();
    let text = text.ok().flatten().map(|t| t.to_string_lossy());
    let link = link.ok().flatten().map(|l| l.to_string_lossy());
    match (text.filter(|t| !t.trim().is_empty()), link) {
        (Some(text), Some(link)) if !text.contains(&link) => Some(format!("{text}\n{link}")),
        (Some(text), _) => Some(text),
        (None, link) => link,
    }
}

fn files(data: &DataPackageView, keep_dir: &Path) -> Result<Vec<String>> {
    if !data.Contains(&StandardDataFormats::StorageItems()?)? {
        return Ok(Vec::new());
    }
    let items = data.GetStorageItemsAsync()?.join()?;
    let mut paths = Vec::new();
    for index in 0..items.Size()? {
        if let Some(path) = file(&items.GetAt(index)?, keep_dir, index) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// A shared file's path; `None` for a folder, or a file that is nowhere on the disk.
fn file(item: &IStorageItem, keep_dir: &Path, index: u32) -> Option<String> {
    if !item.IsOfType(StorageItemTypes::File).ok()? {
        return None;
    }
    let path = PathBuf::from(item.Path().ok()?.to_os_string());
    if path.as_os_str().is_empty() {
        return None;
    }
    if !is_temporary(&path) {
        return Some(path.to_str()?.to_owned());
    }
    let folder = keep_dir.join(index.to_string());
    fs::create_dir_all(&folder).ok()?;
    let copy = folder.join(path.file_name()?);
    fs::copy(&path, &copy).ok()?;
    Some(copy.to_str()?.to_owned())
}

/// Files under AppData\Local (the temporary folder, other apps' own) may go when the share is done.
fn is_temporary(path: &Path) -> bool {
    path.starts_with(std::env::temp_dir())
        || path
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("\\appdata\\local\\")
}
