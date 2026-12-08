use crate::delete::{copy_path_to_dir, copy_recursive};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

// Archive tools run as child processes and cannot use the app's open-panel
// grants. Keep their inputs and outputs inside the app container.
struct Workspace(PathBuf);

impl Workspace {
    fn new(container: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(container)?;
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = container.join(format!("archive-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn zstd_archive(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    name.ends_with(".tar.zst") || name.ends_with(".tzst")
}

pub(super) fn create(
    container: &Path,
    base: &Path,
    members: &[String],
    destination: &Path,
) -> Result<(), String> {
    let workspace = Workspace::new(container).map_err(|error| error.to_string())?;
    let input = workspace.0.join("input");
    fs::create_dir(&input).map_err(|error| error.to_string())?;
    for member in members {
        let source = base.join(member);
        let staged = input.join(member);
        let meta = fs::symlink_metadata(&source).map_err(|error| error.to_string())?;
        if meta.is_dir() {
            let canonical = source.canonicalize().map_err(|error| error.to_string())?;
            if workspace.0.starts_with(canonical) {
                return Err("The archive cannot include its own staging directory.".into());
            }
        }
        if staged.symlink_metadata().is_err() {
            if let Some(parent) = staged.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            copy_recursive(&source, &staged).map_err(|error| error.to_string())?;
        }
    }
    let name = destination.file_name().ok_or("Archive name is missing.")?;
    let output = workspace.0.join("output");
    let staged_archive = output.join(name);
    if zstd_archive(destination) {
        let tar = output.join("contents.tar");
        super::create_archive_direct(&input, members, &tar, true)?;
        let source = File::open(tar).map_err(|error| error.to_string())?;
        let target = File::create(&staged_archive).map_err(|error| error.to_string())?;
        zstd::stream::copy_encode(source, target, 3).map_err(|error| error.to_string())?;
    } else {
        super::create_archive_direct(&input, members, &staged_archive, true)?;
    }
    if let Some(parent) = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut source = File::open(staged_archive).map_err(|error| error.to_string())?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| error.to_string())?;
    let copied = io::copy(&mut source, &mut target).and_then(|_| target.sync_all());
    if let Err(error) = copied {
        drop(target);
        let _ = fs::remove_file(destination);
        return Err(error.to_string());
    }
    Ok(())
}

pub(super) fn extract(container: &Path, archive: &Path, destination: &Path) -> Result<(), String> {
    let workspace = Workspace::new(container).map_err(|error| error.to_string())?;
    let input = workspace.0.join("input");
    fs::create_dir(&input).map_err(|error| error.to_string())?;
    let name = archive.file_name().ok_or("Archive name is missing.")?;
    let staged_archive = if zstd_archive(archive) {
        let tar = input.join("contents.tar");
        let source = File::open(archive).map_err(|error| error.to_string())?;
        let target = File::create(&tar).map_err(|error| error.to_string())?;
        zstd::stream::copy_decode(source, target).map_err(|error| error.to_string())?;
        tar
    } else {
        let staged = input.join(name);
        fs::copy(archive, &staged).map_err(|error| error.to_string())?;
        staged
    };
    let output = workspace.0.join("output");
    super::extract_archive_direct(&staged_archive, &output)?;
    let entries = fs::read_dir(output)
        .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
        .map_err(|error| error.to_string())?;
    for entry in &entries {
        let path = destination.join(entry.file_name());
        match path.symlink_metadata() {
            Ok(_) => return Err(format!("An entry already exists at {}.", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    let mut copied = Vec::<PathBuf>::new();
    for entry in entries {
        match copy_path_to_dir(&entry.path(), destination) {
            Ok(path) => copied.push(path),
            Err(error) => {
                for path in copied {
                    if path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
                        let _ = fs::remove_dir_all(path);
                    } else {
                        let _ = fs::remove_file(path);
                    }
                }
                return Err(error.to_string());
            }
        }
    }
    Ok(())
}
