use dirsize_core::report::{Column, ReportFormat};
use dirsize_core::{NodeId, TreeStore};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FormatKind {
    Csv,
    Html,
    Xlsx,
    Pdf,
}

impl FormatKind {
    pub const ALL: [Self; 4] = [Self::Csv, Self::Html, Self::Xlsx, Self::Pdf];
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Html => "html",
            Self::Xlsx => "xlsx",
            Self::Pdf => "pdf",
        }
    }
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        Self::ALL
            .into_iter()
            .find(|f| f.extension().eq_ignore_ascii_case(ext))
    }
    pub fn save(
        self,
        path: &Path,
        store: &TreeStore,
        root: NodeId,
        rows: &[NodeId],
        de: bool,
        columns: &[Column],
    ) -> io::Result<()> {
        if columns.is_empty() {
            return Err(io::Error::other(
                "Mindestens eine Spalte auswählen / Select a column",
            ));
        }
        super::save_new(path, |out| match self {
            Self::Csv | Self::Html => {
                let format = if self == Self::Csv {
                    ReportFormat::Csv
                } else {
                    ReportFormat::Html
                };
                format.write_columns(out, store, root, rows, de, columns)
            }
            Self::Xlsx => super::xlsx::write(out, store, rows, de, columns),
            Self::Pdf => {
                let dir = dirsize_core::temp_dir::TempDir::new()?;
                let html = dir.path().join("report.html");
                let mut src = std::io::BufWriter::new(File::create(&html)?);
                ReportFormat::Html.write_columns(&mut src, store, root, rows, de, columns)?;
                src.flush()?;
                drop(src);
                let pdf = dir.path().join("report.pdf");
                render_pdf(dir.path(), &html, &pdf)?;
                io::copy(&mut File::open(pdf)?, out)?;
                Ok(())
            }
        })
    }
}

fn browsers() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut paths = Vec::new();
        for key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(dir) = std::env::var_os(key) {
                for sub in [
                    r"Microsoft\Edge\Application\msedge.exe",
                    r"Google\Chrome\Application\chrome.exe",
                ] {
                    paths.push(Path::new(&dir).join(sub));
                }
            }
        }
        paths
    }
    #[cfg(target_os = "macos")]
    {
        ["Google Chrome", "Microsoft Edge", "Chromium"]
            .iter()
            .map(|name| PathBuf::from(format!("/Applications/{name}.app/Contents/MacOS/{name}")))
            .collect()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "microsoft-edge",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    }
}

fn render_pdf(dir: &Path, html: &Path, pdf: &Path) -> io::Result<()> {
    for browser in browsers() {
        let mut cmd = Command::new(browser);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = match cmd
            .args([
                "--headless",
                "--disable-extensions",
                "--disable-background-networking",
                "--no-first-run",
                "--no-pdf-header-footer",
            ])
            .arg(format!("--user-data-dir={}", dir.join("profile").display()))
            .arg(format!("--print-to-pdf={}", pdf.display()))
            .arg(html)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                if status.success() && pdf.metadata().is_ok_and(|m| m.len() > 4) {
                    return Ok(());
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "PDF export timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Err(io::Error::other("PDF benötigt einen ausführbaren Edge, Chrome oder Chromium. Alternativ HTML im Browser drucken. / PDF requires Edge, Chrome or Chromium."))
}

pub fn parse_columns(text: &str) -> Result<Vec<Column>, String> {
    let mut columns = Vec::new();
    for token in text.split(',').map(str::trim) {
        let c = Column::ALL
            .into_iter()
            .find(|c| c.key() == token)
            .ok_or_else(|| format!("Unknown column: {token}"))?;
        if columns.contains(&c) {
            return Err(format!("Duplicate column: {token}"));
        }
        columns.push(c);
    }
    Ok(columns)
}
