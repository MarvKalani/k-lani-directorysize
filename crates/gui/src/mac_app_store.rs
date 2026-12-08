use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};
use objc2_foundation::{NSArray, NSHomeDirectory, NSURL};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

// Each open panel extends the process sandbox for the chosen folder. Keep the
// corresponding roots on the GUI thread for navigation during this session.
thread_local! {
    static SELECTED_FOLDERS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn configure_storage() {
    let app_support = PathBuf::from(NSHomeDirectory().to_string())
        .join("Library/Application Support/K-LANI DirectorySize");
    dirsize_core::set_app_storage_directory(app_support);
}

pub(super) fn pick_folder(initial: Option<&Path>) -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    if let Some(url) = initial
        .filter(|path| path.is_absolute())
        .and_then(NSURL::from_file_path)
    {
        panel.setDirectoryURL(Some(&url));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let path = panel.URL()?.to_file_path()?.canonicalize().ok()?;
    SELECTED_FOLDERS.with_borrow_mut(|folders| {
        if !folders.iter().any(|folder| path.starts_with(folder)) {
            folders.push(path.clone());
        }
    });
    Some(path)
}

pub(super) fn can_scan(path: &Path) -> bool {
    path.canonicalize().is_ok_and(|path| {
        SELECTED_FOLDERS
            .with_borrow(|folders| folders.iter().any(|folder| path.starts_with(folder)))
    })
}

pub(super) fn open_file(path: &Path) -> Result<(), String> {
    let url = NSURL::from_file_path(path).ok_or("Invalid file path.")?;
    if NSWorkspace::sharedWorkspace().openURL(&url) {
        Ok(())
    } else {
        Err("macOS could not open this file.".into())
    }
}

pub(super) fn reveal_file(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        return open_file(path);
    }
    let url = NSURL::from_file_path(path).ok_or("Invalid file path.")?;
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
    Ok(())
}
