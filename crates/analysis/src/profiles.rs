//! Explain the mix of data, never infer a person's profession or grant deletion rights.
//! Detection only consults the existing scan. Content is read on explicit drill-down.
mod deep;
pub use deep::{Job, Report, ResultSet};
use dirsize_core::{cleanup::scope::Scope, NodeId, TreeStore};
use std::collections::BTreeMap;

const MIB: u64 = 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Profile {
    Dev,
    Ai,
    Photos,
    Video,
    General,
    Disks,
    Logs,
}
pub const ALL: [Profile; 7] = [
    Profile::Dev,
    Profile::Ai,
    Profile::Photos,
    Profile::Video,
    Profile::General,
    Profile::Disks,
    Profile::Logs,
];

impl Profile {
    pub fn id(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Ai => "ai",
            Self::Photos => "photos",
            Self::Video => "video",
            Self::General => "general",
            Self::Disks => "disks",
            Self::Logs => "logs",
        }
    }
    pub fn label(self, de: bool) -> &'static str {
        let (a, b) = match self {
            Self::Dev => ("Entwicklung", "Development"),
            Self::Ai => ("KI-Modelle", "AI models"),
            Self::Photos => ("Fotos und Bilder", "Photos and images"),
            Self::Video => ("Video", "Video"),
            Self::General => ("Dokumente und Downloads", "Documents and downloads"),
            Self::Disks => (
                "Virtuelle Maschinen und Abbilder",
                "Virtual machines and disk images",
            ),
            Self::Logs => ("Protokolle", "Logs"),
        };
        if de {
            a
        } else {
            b
        }
    }
    pub fn advice(self, de: bool) -> &'static str {
        let (a,b)=match self{
            Self::Dev=>("Compiler-Caches können neu entstehen. Den nächsten Build einplanen. Abhängigkeiten über den Paketmanager verwalten.","Compiler caches can be rebuilt. Allow time for the next build. Manage dependencies with the package manager."),
            Self::Ai=>("Varianten und Modellteile können gemeinsam benötigt werden. Das verwendete Modell und den Modellmanager prüfen.","Variants and shards may be required together. Check the active model and its manager."),
            Self::Photos=>("RAW und JPEG können zum selben Motiv gehören. Originale im Fotovergleich prüfen.","RAW and JPEG may show the same subject. Inspect originals in photo comparison."),
            Self::Video=>("Projektverweise und Quelldateien prüfen. Renderdaten in der Schnittsoftware verwalten.","Check project references and sources. Manage renders in your editor."),
            Self::General=>("Installationspakete, Archive und Dokumente vor dem Entfernen auf benötigte Versionen prüfen.","Check which versions of installers, archives and documents you need."),
            Self::Disks=>("Abbilder können laufende Maschinen oder Sicherungen enthalten. Nur über das zuständige Werkzeug verwalten.","Images may contain running machines or backups. Use the associated manager."),
            Self::Logs=>("Bei Wachstum Debug-Stufe, Rotation und Aufbewahrung im Dienst prüfen. Offene Dateien können absichtlich aktiv sein.","For growing logs, check the service's debug level, rotation and retention. Activity may be intentional."),
        };
        if de {
            a
        } else {
            b
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Ord, PartialOrd)]
pub enum Part {
    #[default]
    Other,
    Cargo,
    Node,
    Python,
    Build,
    Nuget,
    Code,
    Gguf,
    Weights,
    Model,
    Tensor,
    ModelCache,
    Browser,
    Raw,
    Image,
    Movie,
    Render,
    Document,
    Archive,
    Installer,
    Download,
    Disk,
    ImageDisk,
    Log,
    Rotated,
}
use Part::*;

impl Part {
    pub fn profile(self) -> Option<Profile> {
        Some(match self {
            Other => return None,
            Cargo | Node | Python | Build | Nuget | Code => Profile::Dev,
            Gguf | Weights | Model | Tensor | ModelCache | Browser => Profile::Ai,
            Raw | Image => Profile::Photos,
            Movie | Render => Profile::Video,
            Document | Archive | Installer | Download => Profile::General,
            Disk | ImageDisk => Profile::Disks,
            Log | Rotated => Profile::Logs,
        })
    }
    pub fn label(self, de: bool) -> &'static str {
        let (a, b) = match self {
            Cargo => ("Rust · target", "Rust · target"),
            Node => ("node_modules", "node_modules"),
            Python => ("Python-Umgebungen", "Python environments"),
            Build => ("Build-Ausgaben", "Build output"),
            Nuget => ("NuGet-Pakete", "NuGet packages"),
            Code => ("Quellcode und Projekte", "Source and projects"),
            Browser => ("Browser-Modelle", "Browser models"),
            Gguf => ("GGUF", "GGUF"),
            Weights => ("Safetensors", "Safetensors"),
            Model => ("MKFP4 / Bitplane", "MKFP4 / Bitplane"),
            Tensor => ("Weitere Modellformate", "Other model formats"),
            ModelCache => ("Modell-Cache", "Model cache"),
            Raw => ("Kamera-RAW", "Camera RAW"),
            Image => ("Bilddateien", "Images"),
            Movie => ("Videodateien", "Video files"),
            Render => ("Render- und Proxydateien", "Renders and proxies"),
            Document => ("Dokumente", "Documents"),
            Archive => ("Archive", "Archives"),
            Installer => ("Installationspakete", "Installers"),
            Download => ("Weitere Downloads", "Other downloads"),
            Disk => ("VM-Datenträger", "VM disks"),
            ImageDisk => ("IMG / ISO", "IMG / ISO"),
            Log => ("Logdateien", "Log files"),
            Rotated => ("Rotierte Protokolle", "Rotated logs"),
            Other => ("Sonstige", "Other"),
        };
        if de {
            a
        } else {
            b
        }
    }
    fn compare(self) -> bool {
        matches!(
            self,
            Nuget
                | Gguf
                | Weights
                | Model
                | Tensor
                | ModelCache
                | Raw
                | Image
                | Movie
                | Render
                | Document
                | Archive
                | Installer
                | Download
        )
    }
}

#[derive(Default, Debug)]
pub struct Bucket {
    pub count: usize,
    pub bytes: u64,
    pub largest: Option<(u64, NodeId)>,
}
#[derive(Default, Debug)]
pub struct Summary {
    pub parts: BTreeMap<Part, Bucket>,
    pub bytes: u64,
    pub files: usize,
    pub markers: usize,
    pub strong: bool,
    pub detected: bool,
}
impl Summary {
    pub fn evidence(&self) -> Vec<(Part, &Bucket)> {
        let mut v = self
            .parts
            .iter()
            .map(|(&part, b)| (part, b))
            .collect::<Vec<_>>();
        v.sort_by_key(|(_, b)| std::cmp::Reverse(b.bytes));
        v
    }
    fn add(&mut self, part: Part, id: NodeId, bytes: u64) {
        let b = self.parts.entry(part).or_default();
        b.count += 1;
        b.bytes += bytes;
        if b.largest.is_none_or(|(size, _)| size < bytes) {
            b.largest = Some((bytes, id));
        }
        self.files += 1;
        self.bytes += bytes;
    }
    fn decide(&mut self, kind: Profile) {
        let mib = self.bytes / MIB;
        let n = self.files;
        let (strong, possible) = match kind {
            Profile::Dev => (
                self.markers >= 2
                    || self.parts.contains_key(&Cargo)
                    || self.parts.contains_key(&Node),
                self.markers > 0 || n >= 100,
            ),
            Profile::Ai => (
                mib >= 64
                    && (self.parts.contains_key(&Gguf)
                        || self.parts.contains_key(&Weights)
                        || self.parts.contains_key(&Model)
                        || self.parts.contains_key(&ModelCache)),
                self.parts
                    .iter()
                    .any(|(part, b)| *part != Browser && (b.bytes >= 8 * MIB || b.count >= 3)),
            ),
            Profile::Photos => (
                self.parts.get(&Raw).is_some_and(|b| b.count >= 5)
                    || self.markers >= 100 && self.markers * 2 >= n && mib >= 500,
                n >= 20 || mib >= 100,
            ),
            Profile::Video => (
                self.parts.contains_key(&Render) || n >= 20 && mib >= 10_240,
                n >= 3 || mib >= 100,
            ),
            Profile::General => (
                self.markers >= 10 || n >= 100 && mib >= 1024,
                n >= 10 || mib >= 100,
            ),
            Profile::Disks => (self.parts.contains_key(&Disk) && mib >= 64, mib >= 64),
            Profile::Logs => (
                mib >= 256
                    || self
                        .parts
                        .get(&Rotated)
                        .is_some_and(|b| b.count >= 10 && mib >= 32),
                n >= 10 || mib >= 10,
            ),
        };
        self.strong = strong;
        self.detected = strong || possible;
    }
}

pub struct Detection {
    tags: Vec<Part>,
    pub stats: BTreeMap<Profile, Summary>,
    pub unclassified: u64,
    root: std::path::PathBuf,
    generation: u64,
}

fn eq(name: &[u8], part: &[u8]) -> bool {
    name.eq_ignore_ascii_case(part)
}
fn any(name: &[u8], parts: &[&[u8]]) -> bool {
    parts.iter().any(|p| eq(name, p))
}
fn extension(name: &[u8]) -> &[u8] {
    name.iter()
        .rposition(|b| *b == b'.')
        .map_or(&[], |i| &name[i + 1..])
}
fn sibling(store: &TreeStore, id: NodeId, name: &[u8]) -> bool {
    store.children(id).any(|i| {
        eq(store.name_bytes(i), name)
            && store.get(i).is_some_and(|n| !n.is_symlink() && !n.is_dir())
    })
}
fn directory(store: &TreeStore, id: NodeId, parent: NodeId, inherited: Part, name: &[u8]) -> Part {
    if matches!(
        inherited,
        Cargo | Node | Python | Build | Nuget | ModelCache | Render | Browser
    ) {
        return inherited;
    }
    if eq(name, b"target")
        && (parent.is_some() && sibling(store, parent, b"Cargo.toml")
            || sibling(store, id, b".rustc_info.json"))
    {
        return Cargo;
    }
    if eq(name, b"node_modules") {
        return Node;
    }
    if eq(name, b"site-packages")
        || eq(name, b"__pycache__")
        || any(name, &[b".venv", b"venv"]) && sibling(store, id, b"pyvenv.cfg")
    {
        return Python;
    }
    if eq(name, b".nuget")
        || eq(name, b"packages")
            && store.children(id).any(|i| {
                store
                    .file_name(i)
                    .to_string_lossy()
                    .split('.')
                    .rev()
                    .take(3)
                    .filter(|s| s.parse::<u32>().is_ok())
                    .count()
                    == 3
            })
    {
        return Nuget;
    }
    if eq(name, b"CMakeFiles") || eq(name, b"build") && sibling(store, id, b"CMakeCache.txt") {
        return Build;
    }
    if eq(name, b"optimization_guide_model_store") {
        return Browser;
    }
    if eq(name, b"huggingface")
        || eq(name, b"hub")
            && store
                .children(id)
                .any(|i| store.name_bytes(i).starts_with(b"models--"))
    {
        return ModelCache;
    }
    if any(
        name,
        &[
            b"Render Cache",
            b"CacheClip",
            b"Adobe Premiere Pro Video Previews",
            b"Proxy Media",
            b"Optimized Media",
        ],
    ) {
        return Render;
    }
    if eq(name, b"Downloads") {
        return Download;
    }
    inherited
}

// Limit rotation detection to log-shaped names: versioned archives are not logs.
fn log_part(name: &[u8], ext: &[u8]) -> Option<Part> {
    if eq(ext, b"log") {
        return Some(Log);
    }
    if eq(name, b"syslog") || eq(ext, b"etl") {
        return Some(Log);
    }
    if name.len() < 6 || !name.windows(5).any(|w| eq(w, b".log.") || eq(w, b".log-")) {
        return None;
    }
    let lower = std::str::from_utf8(name).ok()?.to_ascii_lowercase();
    let (_, suffix) = lower
        .rsplit_once(".log.")
        .or_else(|| lower.rsplit_once(".log-"))?;
    let suffix = if let Some((s, e)) = suffix.rsplit_once('.') {
        if matches!(e, "gz" | "xz" | "bz2" | "zst" | "zip") {
            s
        } else {
            suffix
        }
    } else {
        suffix
    };
    (matches!(suffix, "gz" | "xz" | "bz2" | "zst" | "zip")
        || suffix.bytes().any(|c| c.is_ascii_digit())
            && suffix
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'-' | b'_' | b'.')))
    .then_some(Rotated)
}

fn classify(name: &[u8], context: Part, len: u64) -> Part {
    let ext = extension(name);
    if context == Browser {
        return Browser;
    }
    if let Some(kind) = log_part(name, ext) {
        return kind;
    }
    if any(
        ext,
        &[b"qcow2", b"vhd", b"vhdx", b"vmdk", b"vdi", b"vhdset"],
    ) {
        return Disk;
    }
    if any(ext, &[b"iso", b"img"]) && len >= MIB {
        return ImageDisk;
    }
    if eq(ext, b"gguf") {
        return Gguf;
    }
    if eq(ext, b"safetensors") {
        return Weights;
    }
    if any(ext, &[b"mkfp4", b"bitplane"]) {
        return Model;
    }
    if any(ext, &[b"onnx", b"ckpt", b"tflite"])
        || len >= MIB
            && (any(ext, &[b"pt", b"pth"])
                || eq(ext, b"bin")
                    && [b"ggml-".as_slice(), b"pytorch_model", b"model-"]
                        .iter()
                        .any(|s| name.starts_with(s)))
    {
        return Tensor;
    }
    if matches!(
        context,
        Cargo | Node | Python | Build | Nuget | ModelCache | Render
    ) {
        return context;
    }
    if any(ext, &[b"nupkg", b"snupkg"]) {
        return Nuget;
    }
    if any(
        ext,
        &[
            b"mov", b"mp4", b"mkv", b"avi", b"webm", b"mts", b"m2ts", b"mxf", b"m4v", b"wmv",
            b"r3d",
        ],
    ) {
        return Movie;
    }
    if any(
        ext,
        &[
            b"cr2", b"cr3", b"nef", b"arw", b"dng", b"raf", b"orf", b"rw2",
        ],
    ) {
        return Raw;
    }
    if any(
        ext,
        &[
            b"jpeg", b"jpg", b"heif", b"heic", b"png", b"webp", b"avif", b"tiff", b"tif",
        ],
    ) && len >= 128 * 1024
    {
        return Image;
    }
    if any(
        ext,
        &[
            b"pdf", b"docx", b"doc", b"odt", b"xlsx", b"ods", b"pptx", b"epub",
        ],
    ) {
        return Document;
    }
    if any(ext, &[b"zip", b"rar", b"7z", b"tar", b"tgz"])
        || name.ends_with(b".tar.gz")
        || name.ends_with(b".tar.xz")
        || name.ends_with(b".tar.zst")
    {
        return Archive;
    }
    if any(
        ext,
        &[b"msi", b"msix", b"pkg", b"dmg", b"deb", b"rpm", b"appimage"],
    ) || eq(ext, b"exe") && name.windows(5).any(|s| eq(s, b"setup"))
    {
        return Installer;
    }
    if any(
        ext,
        &[
            b"rs", b"cpp", b"cc", b"c", b"h", b"hpp", b"py", b"ts", b"jsx", b"tsx", b"go", b"cs",
            b"java", b"swift", b"csproj", b"kt",
        ],
    ) || manifest(name)
    {
        return Code;
    }
    if any(ext, &[b"rlib", b"rmeta", b"dwo", b"pdb", b"obj", b"pyc"]) {
        return Build;
    }
    context
}
fn manifest(name: &[u8]) -> bool {
    any(
        name,
        &[
            b"Cargo.toml",
            b"package.json",
            b"pyproject.toml",
            b"go.mod",
            b"pom.xml",
            b"CMakeLists.txt",
        ],
    ) || eq(extension(name), b"csproj")
}

impl Detection {
    pub fn new(store: &TreeStore, area: &Scope) -> Self {
        let mut tags = vec![Other; store.len()];
        let mut stats: BTreeMap<_, _> = ALL.into_iter().map(|k| (k, Summary::default())).collect();
        let mut unclassified = 0;
        let mut databases = std::collections::HashMap::new();
        for i in 0..store.len() {
            let id = NodeId(i as u32);
            if !area.contains(id) {
                continue;
            }
            let Some(node) = store.get(id) else { continue };
            let name = store.name_bytes(id);
            let inherited = tags.get(node.parent.index()).copied().unwrap_or_default();
            if node.is_dir() {
                tags[i] = directory(store, id, node.parent, inherited, name);
                continue;
            }
            if node.is_hardlink_deduped() {
                continue;
            }
            let mut tag = classify(name, inherited, node.logical_size);
            // LevelDB and similar stores use numeric .log files for recovery.
            if tag == Log
                && name.len() > 4
                && name[..name.len() - 4].iter().all(u8::is_ascii_digit)
                && *databases
                    .entry(node.parent)
                    .or_insert_with(|| sibling(store, node.parent, b"CURRENT"))
            {
                tag = Other;
            }
            tags[i] = tag;
            let Some(kind) = tag.profile() else {
                unclassified += node.allocated_size;
                continue;
            };
            let s = stats.get_mut(&kind).unwrap();
            s.add(tag, id, node.allocated_size);
            if tag == Code && manifest(name)
                || tag == Image && any(extension(name), &[b"jpg", b"jpeg", b"heic", b"heif"])
                || kind == Profile::General && inherited == Download
            {
                s.markers += 1;
            }
        }
        for (&kind, s) in &mut stats {
            s.decide(kind);
        }
        Self {
            tags,
            stats,
            unclassified,
            root: store.root_path().to_owned(),
            generation: store.generation(),
        }
    }
}

pub fn ignored(text: &str) -> Vec<Profile> {
    let list = text
        .lines()
        .filter_map(|s| s.trim().strip_prefix("profile_ignore="))
        .next_back()
        .unwrap_or("");
    ALL.into_iter()
        .filter(|k| list.split(',').any(|name| name == k.id()))
        .collect()
}
