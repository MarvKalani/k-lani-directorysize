use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

/// Kompakter 4-Byte Knoten-Index in der flachen Arena (bis zu ~4 Mrd. Knoten).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Debug)]
pub struct NodeId(pub u32);

impl NodeId {
    pub const NONE: NodeId = NodeId(u32::MAX);
    pub const ROOT: NodeId = NodeId(0);

    #[inline]
    pub const fn is_none(self) -> bool {
        self.0 == u32::MAX
    }

    #[inline]
    pub const fn is_some(self) -> bool {
        self.0 != u32::MAX
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Bitflags (6 Bit), gepackt in die oberen 6 Bit von `Node::name_len_and_flags`.
pub mod flags {
    pub const DIR: u16 = 1 << 0;
    pub const SYMLINK: u16 = 1 << 1;
    pub const HARDLINK_PRIMARY: u16 = 1 << 2;
    pub const HARDLINK_DEDUPED: u16 = 1 << 3;
    pub const DELETED: u16 = 1 << 4;
    pub const ERROR: u16 = 1 << 5;
}

const NAME_LEN_MASK: u16 = 0x03FF; // 10 Bit -> max 1023 Bytes pro Dateiname
const FLAGS_SHIFT: u32 = 10;

/// Kompakter, cacheline-freundlicher Dateisystem-Knoten (exakt 56 Bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Node {
    /// Eigene Größe (Datei/Symlink) bzw. rekursive Summe aller Dateien im Unterbaum (Ordner).
    pub logical_size: u64,
    /// Belegter Speicherplatz (st_blocks * 512) inkl. eigener Verzeichnis-Blöcke (Ordner).
    pub allocated_size: u64,
    /// Änderungszeitpunkt (Unix-Sekunden).
    pub mtime_secs: i64,
    /// Elternknoten (`NodeId::NONE` bei Root).
    pub parent: NodeId,
    /// Kopf der intrusiven doppelt verketteten Kind-Liste (`NodeId::NONE` falls leer).
    pub first_child: NodeId,
    /// Vorheriger Geschwisterknoten für O(1)-Aushängen.
    pub prev_sibling: NodeId,
    /// Nächster Geschwisterknoten.
    pub next_sibling: NodeId,
    /// Rekursive Anzahl Dateien im Unterbaum (0 bei einzelner Datei).
    pub file_count: u32,
    /// Rekursive Anzahl Unterordner im Unterbaum.
    pub dir_count: u32,
    /// Start-Offset im `StringSlab`.
    pub name_offset: u32,
    /// Untere 10 Bit = Name-Länge (0..=1023), obere 6 Bit = `flags::*`.
    name_len_and_flags: u16,
    /// Internierte Dateiendung (`0` = keine Endung / Ordner).
    pub ext_id: u16,
}

const _: () = assert!(std::mem::size_of::<Node>() == 56);

impl Node {
    #[inline]
    #[allow(clippy::too_many_arguments)] // spiegelt die gepackten Node-Felder 1:1
    pub fn new(
        parent: NodeId,
        name_offset: u32,
        name_len: usize,
        ext_id: u16,
        node_flags: u16,
        logical_size: u64,
        allocated_size: u64,
        mtime_secs: i64,
    ) -> Self {
        let clamped_len = (name_len.min(NAME_LEN_MASK as usize)) as u16;
        let packed = clamped_len | ((node_flags & 0x3F) << FLAGS_SHIFT);
        Self {
            logical_size,
            allocated_size,
            mtime_secs,
            parent,
            first_child: NodeId::NONE,
            prev_sibling: NodeId::NONE,
            next_sibling: NodeId::NONE,
            file_count: 0,
            dir_count: 0,
            name_offset,
            name_len_and_flags: packed,
            ext_id,
        }
    }

    #[inline]
    pub const fn name_len(&self) -> usize {
        (self.name_len_and_flags & NAME_LEN_MASK) as usize
    }

    #[inline]
    pub const fn flags(&self) -> u16 {
        self.name_len_and_flags >> FLAGS_SHIFT
    }

    #[inline]
    pub fn set_flag(&mut self, flag: u16) {
        self.name_len_and_flags |= (flag & 0x3F) << FLAGS_SHIFT;
    }

    #[inline]
    pub fn clear_flag(&mut self, flag: u16) {
        self.name_len_and_flags &= !((flag & 0x3F) << FLAGS_SHIFT);
    }

    #[inline]
    pub const fn is_dir(&self) -> bool {
        (self.flags() & flags::DIR) != 0
    }

    #[inline]
    pub const fn is_symlink(&self) -> bool {
        (self.flags() & flags::SYMLINK) != 0
    }

    #[inline]
    pub const fn is_hardlink_primary(&self) -> bool {
        (self.flags() & flags::HARDLINK_PRIMARY) != 0
    }

    #[inline]
    pub const fn is_hardlink_deduped(&self) -> bool {
        (self.flags() & flags::HARDLINK_DEDUPED) != 0
    }

    #[inline]
    pub const fn is_deleted(&self) -> bool {
        (self.flags() & flags::DELETED) != 0
    }

    #[inline]
    pub const fn has_error(&self) -> bool {
        (self.flags() & flags::ERROR) != 0
    }
}

/// Zusammenhängender Byte-Puffer für alle Dateinamen (0 Heap-Allokationen pro Datei).
#[derive(Default, Clone, Debug)]
pub struct StringSlab {
    data: Vec<u8>,
}

impl StringSlab {
    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            data: Vec::with_capacity(bytes),
        }
    }

    #[inline]
    pub fn push(&mut self, bytes: &[u8]) -> (u32, usize) {
        let len = bytes.len().min(NAME_LEN_MASK as usize);
        let offset = self.data.len() as u32;
        self.data.extend_from_slice(&bytes[..len]);
        (offset, len)
    }

    #[inline]
    pub fn get(&self, offset: u32, len: usize) -> &[u8] {
        let start = offset as usize;
        let end = start + len;
        &self.data[start..end]
    }

    #[inline]
    pub fn bytes_used(&self) -> usize {
        self.data.len()
    }

    #[inline]
    pub fn bytes_capacity(&self) -> usize {
        self.data.capacity()
    }
}

/// Aggregierte Statistik pro Dateiendung.
#[derive(Copy, Clone, Default, Debug)]
pub struct ExtensionStat {
    pub file_count: u64,
    pub logical_size: u64,
    pub allocated_size: u64,
}

/// Internierungstabelle für Dateiendungen (`u16`-IDs).
#[derive(Clone, Debug)]
pub struct ExtensionTable {
    names: Vec<String>,
    index: HashMap<String, u16>,
    stats: Vec<ExtensionStat>,
}

impl Default for ExtensionTable {
    fn default() -> Self {
        Self {
            names: vec![String::new()],
            index: HashMap::new(),
            stats: vec![ExtensionStat::default()],
        }
    }
}

impl ExtensionTable {
    pub fn intern_from_name(&mut self, name: &[u8]) -> u16 {
        let Some(ext_bytes) = extract_ext_bytes(name) else {
            return 0;
        };
        let mut buffer = [0; MAX_EXTENSION_LEN];
        let lower = &mut buffer[..ext_bytes.len()];
        lower.copy_from_slice(ext_bytes);
        lower.make_ascii_lowercase();
        let lower = std::str::from_utf8(lower).expect("extract_ext_bytes returns ASCII");
        if let Some(&id) = self.index.get(lower) {
            return id;
        }
        if self.names.len() >= u16::MAX as usize {
            return 0;
        }
        let id = self.names.len() as u16;
        self.index.insert(lower.to_owned(), id);
        self.names.push(lower.to_owned());
        self.stats.push(ExtensionStat::default());
        id
    }

    #[inline]
    pub fn add_file(&mut self, ext_id: u16, logical: u64, allocated: u64) {
        if let Some(st) = self.stats.get_mut(ext_id as usize) {
            st.file_count += 1;
            st.logical_size = st.logical_size.saturating_add(logical);
            st.allocated_size = st.allocated_size.saturating_add(allocated);
        }
    }

    #[inline]
    pub fn remove_file(&mut self, ext_id: u16, logical: u64, allocated: u64) {
        if let Some(st) = self.stats.get_mut(ext_id as usize) {
            st.file_count = st.file_count.saturating_sub(1);
            st.logical_size = st.logical_size.saturating_sub(logical);
            st.allocated_size = st.allocated_size.saturating_sub(allocated);
        }
    }

    #[inline]
    pub fn name(&self, ext_id: u16) -> &str {
        self.names
            .get(ext_id as usize)
            .map(|s| s.as_str())
            .unwrap_or("")
    }

    pub fn top_by_allocated(&self, limit: usize) -> Vec<(&str, ExtensionStat)> {
        let mut items: Vec<(&str, ExtensionStat)> = self
            .names
            .iter()
            .zip(self.stats.iter())
            .filter(|(_, st)| st.file_count > 0)
            .map(|(n, st)| {
                (
                    if n.is_empty() {
                        crate::NO_EXTENSION
                    } else {
                        n.as_str()
                    },
                    *st,
                )
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.1.allocated_size));
        items.truncate(limit);
        items
    }

    pub fn approx_bytes(&self) -> usize {
        let names_mem: usize = self
            .names
            .iter()
            .map(|s| std::mem::size_of::<String>() + s.capacity())
            .sum();
        let stats_mem = self.stats.capacity() * std::mem::size_of::<ExtensionStat>();
        let map_mem = self.index.capacity() * (std::mem::size_of::<(String, u16)>() + 16);
        names_mem + stats_mem + map_mem
    }
}

const MAX_EXTENSION_LEN: usize = 16;

fn extract_ext_bytes(name: &[u8]) -> Option<&[u8]> {
    if name.len() < 3 {
        return None;
    }
    let dot_pos = name.iter().rposition(|&b| b == b'.')?;
    // Versteckte Dateien wie `.gitignore` haben keine Endung
    if dot_pos == 0 || dot_pos + 1 >= name.len() {
        return None;
    }
    let ext = &name[dot_pos + 1..];
    if ext.len() > MAX_EXTENSION_LEN || !ext.iter().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext)
}

#[derive(Clone, Debug)]
struct HardlinkGroup {
    /// Includes names outside the scan. A missing name must never imply freed space.
    volume_links: u64,
    logical_size: u64,
    allocated_size: u64,
    primary: NodeId,
    links: Vec<NodeId>,
}

/// Hardlink-Deduplizierungstabelle – nur für Inodes mit `nlink > 1` belegt (0 Bytes für Normaldateien).
#[derive(Default, Clone, Debug)]
struct HardlinkTable {
    groups: HashMap<(u64, u64), HardlinkGroup>,
    node_to_key: HashMap<NodeId, (u64, u64)>,
}

impl HardlinkTable {
    fn register(
        &mut self,
        node_id: NodeId,
        dev: u64,
        ino: u64,
        volume_links: u64,
        logical_size: u64,
        allocated_size: u64,
    ) -> bool {
        let key = (dev, ino);
        self.node_to_key.insert(node_id, key);
        if let Some(group) = self.groups.get_mut(&key) {
            group.volume_links = group.volume_links.max(volume_links);
            group.links.push(node_id);
            false // Duplikat -> Größe nicht doppelt zählen
        } else {
            self.groups.insert(
                key,
                HardlinkGroup {
                    volume_links,
                    logical_size,
                    allocated_size,
                    primary: node_id,
                    links: vec![node_id],
                },
            );
            true // Erster Link -> Primärträger der Größe
        }
    }

    fn key_for_node(&self, node_id: NodeId) -> Option<(u64, u64)> {
        self.node_to_key.get(&node_id).copied()
    }

    fn approx_bytes(&self) -> usize {
        let groups_mem = self.groups.capacity()
            * (std::mem::size_of::<((u64, u64), HardlinkGroup)>() + 16)
            + self
                .groups
                .values()
                .map(|g| g.links.capacity() * std::mem::size_of::<NodeId>())
                .sum::<usize>();
        let rev_mem =
            self.node_to_key.capacity() * (std::mem::size_of::<(NodeId, (u64, u64))>() + 8);
        groups_mem + rev_mem
    }
}

/// Eingabestruktur für das Einfügen eines Dateisystem-Eintrags in die Arena.
#[derive(Copy, Clone, Debug)]
pub struct EntrySpec<'a> {
    pub name: &'a [u8],
    pub is_dir: bool,
    pub is_symlink: bool,
    pub has_error: bool,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub mtime_secs: i64,
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
}

/// Ergebnis eines `add_entry`-Aufrufs für Batched Ancestor Propagation.
#[derive(Copy, Clone, Debug)]
pub struct AddedEntry {
    pub id: NodeId,
    pub counted_logical: u64,
    pub counted_allocated: u64,
    pub counted_files: u32,
    pub counted_dirs: u32,
}

/// Vorzeichenbehaftetes Delta nach In-Place Delete.
#[derive(Copy, Clone, Debug, Default)]
pub struct DeleteDelta {
    pub freed_logical: u64,
    pub freed_allocated: u64,
    pub removed_files: u32,
    pub removed_dirs: u32,
    pub removed_nodes: u32,
}

/// Delta nach Targeted Subtree-Refresh.
#[derive(Copy, Clone, Debug, Default)]
pub struct RefreshDelta {
    pub delta_logical: i64,
    pub delta_allocated: i64,
    pub delta_files: i64,
    pub delta_dirs: i64,
    pub new_nodes_added: usize,
}

/// Exakte Speicher-Aufschlüsselung für KPI-3 (≤ 80 Bytes/Node).
#[derive(Copy, Clone, Debug)]
pub struct MemoryStats {
    pub total_nodes: usize,
    pub live_nodes: usize,
    pub nodes_bytes: usize,
    pub slab_bytes: usize,
    pub extensions_bytes: usize,
    pub hardlinks_bytes: usize,
    pub total_bytes: usize,
    pub bytes_per_node: f64,
}

/// Fehler im Core-Datenmodell.
#[derive(Debug, Clone)]
pub enum CoreError {
    InvalidNode(NodeId),
    CannotDeleteRoot,
    NotADirectory(NodeId),
    AlreadyDeleted(NodeId),
    UnsafePath(PathBuf),
    Io(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::InvalidNode(id) => write!(f, "ungültige NodeId({})", id.0),
            CoreError::CannotDeleteRoot => write!(f, "Wurzelknoten kann nicht gelöscht werden"),
            CoreError::NotADirectory(id) => write!(f, "NodeId({}) ist kein Verzeichnis", id.0),
            CoreError::AlreadyDeleted(id) => write!(f, "NodeId({}) wurde bereits gelöscht", id.0),
            CoreError::UnsafePath(p) => {
                write!(
                    f,
                    "Löschen des geschützten Pfads verweigert: {}",
                    p.display()
                )
            }
            CoreError::Io(msg) => write!(f, "I/O-Fehler: {msg}"),
        }
    }
}

impl std::error::Error for CoreError {}

/// Single Source of Truth: flache Arena, String-Slab, Hardlinks, Extensions & Delta-Engine.
#[derive(Clone, Debug)]
pub struct TreeStore {
    root_path: PathBuf,
    nodes: Vec<Node>,
    slab: StringSlab,
    extensions: ExtensionTable,
    hardlinks: HardlinkTable,
    live_nodes: usize,
    generation: u64,
    /// Eigene Block-Allokation jedes Verzeichnisses für exakten Subtree-Refresh (nur Root-Basis nötig).
    root_own_allocated: u64,
    /// Ordner, die laut Ausschlussliste nicht gelesen wurden (im Baum als „ausgelassen“).
    excluded: std::collections::HashSet<NodeId>,
}

impl TreeStore {
    pub fn new(root_path: PathBuf, root_allocated: u64, root_mtime: i64) -> Self {
        Self::with_capacity(root_path, root_allocated, root_mtime, 1024)
    }

    pub fn with_capacity(
        root_path: PathBuf,
        root_allocated: u64,
        root_mtime: i64,
        estimated_nodes: usize,
    ) -> Self {
        let mut slab = StringSlab::with_capacity(estimated_nodes.saturating_mul(16));
        let root_name_bytes = root_display_name(&root_path);
        let (off, len) = slab.push(root_name_bytes.as_bytes());
        let root_node = Node::new(
            NodeId::NONE,
            off,
            len,
            0,
            flags::DIR,
            0,
            root_allocated,
            root_mtime,
        );
        let mut nodes = Vec::with_capacity(estimated_nodes);
        nodes.push(root_node);
        Self {
            root_path,
            nodes,
            slab,
            extensions: ExtensionTable::default(),
            hardlinks: HardlinkTable::default(),
            live_nodes: 1,
            generation: 1,
            root_own_allocated: root_allocated,
            excluded: Default::default(),
        }
    }

    #[inline]
    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[inline]
    pub fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Makes this tree's generation newer than `other` (a later copy of a scan replaces an
    /// earlier one, and caches keyed on the generation must see the change).
    #[inline]
    pub fn ensure_generation_above(&mut self, other: u64) {
        if self.generation <= other {
            self.generation = other.wrapping_add(1);
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[inline]
    pub fn live_nodes(&self) -> usize {
        self.live_nodes
    }

    #[inline]
    pub fn root(&self) -> &Node {
        &self.nodes[0]
    }

    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        if id.is_none() {
            return None;
        }
        self.nodes.get(id.index())
    }

    #[inline]
    pub fn extensions(&self) -> &ExtensionTable {
        &self.extensions
    }

    #[inline]
    pub fn name_bytes(&self, id: NodeId) -> &[u8] {
        let node = &self.nodes[id.index()];
        self.slab.get(node.name_offset, node.name_len())
    }

    pub fn file_name(&self, id: NodeId) -> &OsStr {
        bytes_to_os_str(self.name_bytes(id))
    }

    pub fn name_lossy(&self, id: NodeId) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(self.name_bytes(id))
    }

    /// Rekonstruiert den vollständigen Dateisystempfad eines Knotens.
    pub fn full_path(&self, id: NodeId) -> PathBuf {
        if id == NodeId::ROOT || id.is_none() {
            return self.root_path.clone();
        }
        let mut chain = Vec::with_capacity(16);
        let mut cur = id;
        while cur.is_some() && cur != NodeId::ROOT {
            chain.push(cur);
            cur = self.nodes[cur.index()].parent;
        }
        let mut path = self.root_path.clone();
        for node_id in chain.into_iter().rev() {
            path.push(self.file_name(node_id));
        }
        path
    }

    /// Liefert die Vorfahrenkette von `NodeId::ROOT` bis `id` (inklusive) für Breadcrumbs & Reveal.
    pub fn ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut chain = Vec::with_capacity(16);
        let mut cur = id;
        while cur.is_some() {
            if let Some(n) = self.get(cur) {
                if n.is_deleted() {
                    break;
                }
                chain.push(cur);
                cur = n.parent;
            } else {
                break;
            }
        }
        chain.reverse();
        chain
    }

    /// Sucht einen Pfad innerhalb dieses Baums (`O(Tiefe × Kinder)`), z. B. für gezielten Ziel-Refresh nach Move/Undo.
    pub fn find_node_by_path(&self, target: &Path) -> Option<NodeId> {
        let rel = target.strip_prefix(&self.root_path).ok()?;
        let mut cur = NodeId::ROOT;
        for comp in rel.components() {
            match comp {
                std::path::Component::CurDir => continue,
                std::path::Component::Normal(seg) => {
                    let mut next = None;
                    for cid in self.children(cur) {
                        if self.file_name(cid) == seg {
                            next = Some(cid);
                            break;
                        }
                    }
                    cur = next?;
                }
                _ => return None,
            }
        }
        if self.get(cur).map(|n| !n.is_deleted()).unwrap_or(false) {
            Some(cur)
        } else {
            None
        }
    }

    /// Bereinigt eine Mehrfachauswahl: entfernt Duplikate, `ROOT`, gelöschte Knoten sowie
    /// alle Kindknoten, deren übergeordneter Ordner bereits mitausgewählt ist.
    pub fn dedup_selection(&self, ids: &[NodeId]) -> Vec<NodeId> {
        use std::collections::HashSet;
        let mut valid_set: HashSet<NodeId> = HashSet::with_capacity(ids.len());
        for &id in ids {
            if id != NodeId::ROOT {
                if let Some(n) = self.get(id) {
                    if !n.is_deleted() {
                        valid_set.insert(id);
                    }
                }
            }
        }
        let mut seen = HashSet::with_capacity(valid_set.len());
        let mut out = Vec::with_capacity(valid_set.len());
        for &id in ids {
            if !valid_set.contains(&id) || !seen.insert(id) {
                continue;
            }
            // Prüfen, ob ein Vorfahre ebenfalls markiert ist
            let mut ancestor_selected = false;
            let mut cur = self.get(id).map(|n| n.parent).unwrap_or(NodeId::NONE);
            while cur.is_some() {
                if valid_set.contains(&cur) {
                    ancestor_selected = true;
                    break;
                }
                cur = self.get(cur).map(|n| n.parent).unwrap_or(NodeId::NONE);
            }
            if !ancestor_selected {
                out.push(id);
            }
        }
        out
    }

    /// Findet die `limit` größten Einzeldateien innerhalb des Unterbaums von `subtree_root`.
    pub fn top_files_in_subtree(
        &self,
        subtree_root: NodeId,
        limit: usize,
        by_allocated: bool,
    ) -> Vec<NodeId> {
        self.top_files_matching(subtree_root, limit, by_allocated, |_, _, _| true)
    }

    pub(crate) fn top_files_matching(
        &self,
        subtree_root: NodeId,
        limit: usize,
        by_allocated: bool,
        mut matches: impl FnMut(NodeId, &Node, u64) -> bool,
    ) -> Vec<NodeId> {
        if limit == 0 || subtree_root.is_none() {
            return Vec::new();
        }
        let Some(start) = self.get(subtree_root) else {
            return Vec::new();
        };
        if start.is_deleted() {
            return Vec::new();
        }
        if !start.is_dir() {
            let size = if by_allocated {
                start.allocated_size
            } else {
                start.logical_size
            };
            return if matches(subtree_root, start, size) {
                vec![subtree_root]
            } else {
                Vec::new()
            };
        }

        // Min-Heap mit (Reverse(size), NodeId) hält genau die Top-`limit` Dateien in O(N log K)
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;

        let mut heap: BinaryHeap<(Reverse<u64>, u32)> = BinaryHeap::new();
        let mut stack = vec![subtree_root];

        while let Some(dir_id) = stack.pop() {
            for cid in self.children(dir_id) {
                let cn = self.nodes[cid.index()];
                if cn.is_dir() {
                    stack.push(cid);
                } else if !cn.is_hardlink_deduped() {
                    let sz = if by_allocated {
                        cn.allocated_size
                    } else {
                        cn.logical_size
                    };
                    if !matches(cid, &cn, sz) {
                        continue;
                    }
                    if heap.len() < limit {
                        heap.push((Reverse(sz), cid.0));
                    } else if let Some(&(Reverse(min_sz), _)) = heap.peek() {
                        if sz > min_sz {
                            heap.pop();
                            heap.push((Reverse(sz), cid.0));
                        }
                    }
                }
            }
        }

        let mut out: Vec<(u64, NodeId)> = heap
            .into_iter()
            .map(|(Reverse(sz), id)| (sz, NodeId(id)))
            .collect();
        out.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        out.into_iter().map(|(_, id)| id).collect()
    }

    /// Aggregiert die Top-Dateiendungen innerhalb von `subtree_root` (für Root O(E) direkt aus Cache).
    pub fn extensions_in_subtree(
        &self,
        subtree_root: NodeId,
        limit: usize,
        by_allocated: bool,
    ) -> Vec<(String, ExtensionStat)> {
        if subtree_root == NodeId::ROOT {
            let mut items: Vec<(String, ExtensionStat)> = self
                .extensions
                .names
                .iter()
                .zip(self.extensions.stats.iter())
                .filter(|(_, st)| st.file_count > 0)
                .map(|(n, st)| {
                    (
                        if n.is_empty() {
                            crate::NO_EXTENSION.to_string()
                        } else {
                            n.clone()
                        },
                        *st,
                    )
                })
                .collect();
            items.sort_unstable_by(|a, b| {
                if by_allocated {
                    b.1.allocated_size.cmp(&a.1.allocated_size)
                } else {
                    b.1.logical_size.cmp(&a.1.logical_size)
                }
            });
            items.truncate(limit);
            return items;
        }

        let mut map: HashMap<u16, ExtensionStat> = HashMap::new();
        let mut stack = vec![subtree_root];
        while let Some(id) = stack.pop() {
            let Some(n) = self.get(id) else { continue };
            if n.is_deleted() {
                continue;
            }
            if n.is_dir() {
                for cid in self.children(id) {
                    stack.push(cid);
                }
            } else if !n.is_hardlink_deduped() {
                let entry = map.entry(n.ext_id).or_default();
                entry.file_count += 1;
                entry.logical_size = entry.logical_size.saturating_add(n.logical_size);
                entry.allocated_size = entry.allocated_size.saturating_add(n.allocated_size);
            }
        }

        let mut items: Vec<(String, ExtensionStat)> = map
            .into_iter()
            .map(|(ext_id, st)| {
                let name = self.extensions.name(ext_id);
                (
                    if name.is_empty() {
                        crate::NO_EXTENSION.to_string()
                    } else {
                        name.to_string()
                    },
                    st,
                )
            })
            .collect();
        items.sort_unstable_by(|a, b| {
            if by_allocated {
                b.1.allocated_size.cmp(&a.1.allocated_size)
            } else {
                b.1.logical_size.cmp(&a.1.logical_size)
            }
        });
        items.truncate(limit);
        items
    }

    /// Iteriert über alle lebenden direkten Kinder eines Ordners.
    pub fn children(&self, parent: NodeId) -> ChildrenIter<'_> {
        let next = self
            .get(parent)
            .map(|n| n.first_child)
            .unwrap_or(NodeId::NONE);
        ChildrenIter { store: self, next }
    }

    /// Fügt einen Eintrag unter `parent` ein (ohne sofortige Ancestor-Propagation -> für Batches!).
    /// Markiert einen Ordner als „beim Scannen ausgelassen“.
    pub fn mark_excluded(&mut self, id: NodeId) {
        self.excluded.insert(id);
    }

    /// Wurde dieser Ordner wegen der Ausschlussliste nicht gelesen?
    pub fn is_excluded(&self, id: NodeId) -> bool {
        !self.excluded.is_empty() && self.excluded.contains(&id)
    }

    /// Anzahl der ausgelassenen Ordner im Baum.
    pub fn excluded_count(&self) -> usize {
        self.excluded
            .iter()
            .filter(|id| self.get(**id).is_some_and(|n| !n.is_deleted()))
            .count()
    }

    pub fn add_entry_unpropagated(&mut self, parent: NodeId, spec: EntrySpec<'_>) -> AddedEntry {
        let id = NodeId(self.nodes.len() as u32);
        let (off, len) = self.slab.push(spec.name);

        let mut node_flags: u16 = 0;
        if spec.is_dir {
            node_flags |= flags::DIR;
        }
        if spec.is_symlink {
            node_flags |= flags::SYMLINK;
        }
        if spec.has_error {
            node_flags |= flags::ERROR;
        }

        let (counted_logical, counted_allocated, ext_id) = if spec.is_dir {
            // Verzeichnis: eigene Block-Allokation zählt zu allocated, logical bleibt 0 (exakt wie uutils du / TreeSize).
            (0u64, spec.allocated_size, 0u16)
        } else {
            let ext_id = if spec.is_symlink {
                0
            } else {
                self.extensions.intern_from_name(spec.name)
            };
            if !spec.is_symlink && spec.nlink > 1 {
                let is_primary = self.hardlinks.register(
                    id,
                    spec.dev,
                    spec.ino,
                    spec.nlink,
                    spec.logical_size,
                    spec.allocated_size,
                );
                if is_primary {
                    node_flags |= flags::HARDLINK_PRIMARY;
                    self.extensions
                        .add_file(ext_id, spec.logical_size, spec.allocated_size);
                    (spec.logical_size, spec.allocated_size, ext_id)
                } else {
                    node_flags |= flags::HARDLINK_DEDUPED;
                    (0, 0, ext_id)
                }
            } else {
                self.extensions
                    .add_file(ext_id, spec.logical_size, spec.allocated_size);
                (spec.logical_size, spec.allocated_size, ext_id)
            }
        };

        let mut node = Node::new(
            parent,
            off,
            len,
            ext_id,
            node_flags,
            counted_logical,
            counted_allocated,
            spec.mtime_secs,
        );

        // O(1) Einfügen am Kopf der doppelt verketteten Kind-Liste von `parent`
        let old_first = self.nodes[parent.index()].first_child;
        node.next_sibling = old_first;
        self.nodes.push(node);
        if old_first.is_some() {
            self.nodes[old_first.index()].prev_sibling = id;
        }
        self.nodes[parent.index()].first_child = id;
        self.live_nodes += 1;

        AddedEntry {
            id,
            counted_logical,
            counted_allocated,
            counted_files: u32::from(!spec.is_dir),
            counted_dirs: u32::from(spec.is_dir),
        }
    }

    /// Propagiert ein vorzeichenbehaftetes Delta von `start` (inklusive) bis `NodeId::ROOT` hoch – O(Tiefe).
    pub fn propagate_delta(
        &mut self,
        mut cur: NodeId,
        d_logical: i64,
        d_allocated: i64,
        d_files: i64,
        d_dirs: i64,
    ) {
        if d_logical == 0 && d_allocated == 0 && d_files == 0 && d_dirs == 0 {
            return;
        }
        while cur.is_some() {
            let node = &mut self.nodes[cur.index()];
            node.logical_size = apply_signed_u64(node.logical_size, d_logical);
            node.allocated_size = apply_signed_u64(node.allocated_size, d_allocated);
            node.file_count = apply_signed_u32(node.file_count, d_files);
            node.dir_count = apply_signed_u32(node.dir_count, d_dirs);
            cur = node.parent;
        }
    }

    /// In-Place Löschen eines Knotens oder ganzen Unterbaums ohne Komplett-Rebuild.
    /// Kosten: O(Unterbaum) für Tombstones + O(Tiefe) für Ancestor-Propagation (< 50 µs typisch).
    pub fn delete_subtree(&mut self, id: NodeId) -> Result<DeleteDelta, CoreError> {
        self.remove_subtree(id, true)
    }

    /// Moving a path out of view, including into trash, preserves its hard link.
    pub fn forget_subtree(&mut self, id: NodeId) -> Result<DeleteDelta, CoreError> {
        self.remove_subtree(id, false)
    }

    fn remove_subtree(&mut self, id: NodeId, unlinked: bool) -> Result<DeleteDelta, CoreError> {
        if id == NodeId::ROOT {
            return Err(CoreError::CannotDeleteRoot);
        }
        let node = *self.get(id).ok_or(CoreError::InvalidNode(id))?;
        if node.is_deleted() {
            return Err(CoreError::AlreadyDeleted(id));
        }

        let parent = node.parent;
        let orig_logical = node.logical_size;
        let orig_allocated = node.allocated_size;
        let removed_files = if node.is_dir() { node.file_count } else { 1 };
        let removed_dirs = if node.is_dir() { node.dir_count + 1 } else { 0 };

        // 1. O(1) Aushängen aus der doppelt verketteten Kind-Liste von `parent`
        self.unlink_from_parent(id);

        // 2. Alle Knoten im Unterbaum einsammeln und als DELETED markieren
        let mut stack = vec![id];
        let mut deleted_nodes = Vec::with_capacity(16);
        while let Some(cur) = stack.pop() {
            let n = &mut self.nodes[cur.index()];
            if n.is_deleted() {
                continue;
            }
            n.set_flag(flags::DELETED);
            let mut child = n.first_child;
            deleted_nodes.push(cur);
            while child.is_some() {
                stack.push(child);
                child = self.nodes[child.index()].next_sibling;
            }
        }

        // 3. Extension-Stats & Hardlink-Ownership bereinigen
        let mut transferred_logical = 0u64;
        let mut transferred_allocated = 0u64;
        for &del_id in &deleted_nodes {
            let n = self.nodes[del_id.index()];
            self.live_nodes = self.live_nodes.saturating_sub(1);
            if !n.is_dir() {
                if n.is_hardlink_primary() || n.is_hardlink_deduped() {
                    if let Some((t_log, t_alloc)) =
                        self.release_hardlink_on_delete(del_id, n, unlinked)
                    {
                        transferred_logical = transferred_logical.saturating_add(t_log);
                        transferred_allocated = transferred_allocated.saturating_add(t_alloc);
                    }
                } else {
                    self.extensions
                        .remove_file(n.ext_id, n.logical_size, n.allocated_size);
                }
            }
        }

        // 4. O(Tiefe) Delta-Propagation ab `parent` bis `ROOT`
        self.propagate_delta(
            parent,
            -(orig_logical as i64),
            -(orig_allocated as i64),
            -(removed_files as i64),
            -(removed_dirs as i64),
        );
        self.bump_generation();

        Ok(DeleteDelta {
            freed_logical: orig_logical.saturating_sub(transferred_logical),
            freed_allocated: orig_allocated.saturating_sub(transferred_allocated),
            removed_files,
            removed_dirs,
            removed_nodes: deleted_nodes.len() as u32,
        })
    }

    /// Targeted Subtree-Refresh: tauscht nur den Inhalt von `target_id` gegen `fresh` aus
    /// und propagiert das exakte Delta bis zur Wurzel – ohne den restlichen Baum anzufassen.
    pub fn replace_subtree(
        &mut self,
        target_id: NodeId,
        fresh: &TreeStore,
    ) -> Result<RefreshDelta, CoreError> {
        let target = *self
            .get(target_id)
            .ok_or(CoreError::InvalidNode(target_id))?;
        if target.is_deleted() {
            return Err(CoreError::AlreadyDeleted(target_id));
        }
        if !target.is_dir() {
            return Err(CoreError::NotADirectory(target_id));
        }

        let old_logical = target.logical_size;
        let old_allocated = target.allocated_size;
        let old_files = target.file_count;
        let old_dirs = target.dir_count;

        // 1. Alte Kinder unter `target_id` markieren und aufräumen
        let mut stack = Vec::new();
        let mut child = target.first_child;
        while child.is_some() {
            stack.push(child);
            child = self.nodes[child.index()].next_sibling;
        }
        self.nodes[target_id.index()].first_child = NodeId::NONE;

        let mut old_descendants = Vec::new();
        while let Some(cur) = stack.pop() {
            let n = &mut self.nodes[cur.index()];
            if n.is_deleted() {
                continue;
            }
            n.set_flag(flags::DELETED);
            let mut c = n.first_child;
            old_descendants.push(cur);
            while c.is_some() {
                stack.push(c);
                c = self.nodes[c.index()].next_sibling;
            }
        }

        for &del_id in &old_descendants {
            let n = self.nodes[del_id.index()];
            self.live_nodes = self.live_nodes.saturating_sub(1);
            if !n.is_dir() {
                if n.is_hardlink_primary() || n.is_hardlink_deduped() {
                    let _ = self.release_hardlink_on_delete(del_id, n, false);
                } else {
                    self.extensions
                        .remove_file(n.ext_id, n.logical_size, n.allocated_size);
                }
            }
        }

        // 2. Zielknoten auf eigene Basiswerte aus `fresh.root()` zurücksetzen
        let fresh_root = fresh.root();
        let fresh_own_allocated = fresh.root_own_allocated;
        {
            let t = &mut self.nodes[target_id.index()];
            t.logical_size = 0;
            t.allocated_size = fresh_own_allocated;
            t.file_count = 0;
            t.dir_count = 0;
            t.mtime_secs = fresh_root.mtime_secs;
        }
        if target_id == NodeId::ROOT {
            self.root_own_allocated = fresh_own_allocated;
        }

        // Der Ordner wurde gerade gelesen, ist also nicht mehr „ausgelassen“.
        self.excluded.remove(&target_id);

        // 3. Frischen Unterbaum iterativ in `self` einhängen (inkl. globaler Hardlink-Dedup!)
        let mut merge_stack: Vec<(NodeId, NodeId)> = vec![(NodeId::ROOT, target_id)];
        let mut new_nodes_added = 0usize;

        while let Some((src_parent, dst_parent)) = merge_stack.pop() {
            let mut batch_logical = 0u64;
            let mut batch_allocated = 0u64;
            let mut batch_files = 0u32;
            let mut batch_dirs = 0u32;

            // Kinder in umgekehrter Reihenfolge einfügen, damit Reihenfolge stabil bleibt
            let mut src_child = fresh.nodes[src_parent.index()].first_child;
            let mut src_children = Vec::new();
            while src_child.is_some() {
                let cn = fresh.nodes[src_child.index()];
                if !cn.is_deleted() {
                    src_children.push(src_child);
                }
                src_child = cn.next_sibling;
            }

            for src_id in src_children.into_iter().rev() {
                let sn = fresh.nodes[src_id.index()];
                let name = fresh.name_bytes(src_id);

                let (dev, ino, nlink, own_logical, own_allocated) = if sn.is_dir() {
                    // Eigene Verzeichnis-Allokation aus fresh rekonstruieren:
                    // dir.allocated_size - sum(direct_children.allocated_size)
                    let mut children_alloc = 0u64;
                    let mut c = sn.first_child;
                    while c.is_some() {
                        let cn = fresh.nodes[c.index()];
                        if !cn.is_deleted() {
                            children_alloc = children_alloc.saturating_add(cn.allocated_size);
                        }
                        c = cn.next_sibling;
                    }
                    let dir_own = sn.allocated_size.saturating_sub(children_alloc);
                    (0, 0, 1, 0, dir_own)
                } else if let Some((dev, ino)) = fresh.hardlinks.key_for_node(src_id) {
                    let grp = &fresh.hardlinks.groups[&(dev, ino)];
                    (
                        dev,
                        ino,
                        grp.volume_links,
                        grp.logical_size,
                        grp.allocated_size,
                    )
                } else {
                    (0, 0, 1, sn.logical_size, sn.allocated_size)
                };

                let added = self.add_entry_unpropagated(
                    dst_parent,
                    EntrySpec {
                        name,
                        is_dir: sn.is_dir(),
                        is_symlink: sn.is_symlink(),
                        has_error: sn.has_error(),
                        logical_size: own_logical,
                        allocated_size: own_allocated,
                        mtime_secs: sn.mtime_secs,
                        dev,
                        ino,
                        nlink,
                    },
                );
                new_nodes_added += 1;
                if fresh.is_excluded(src_id) {
                    self.excluded.insert(added.id);
                }

                batch_logical = batch_logical.saturating_add(added.counted_logical);
                batch_allocated = batch_allocated.saturating_add(added.counted_allocated);
                batch_files += added.counted_files;
                batch_dirs += added.counted_dirs;

                if sn.is_dir() && sn.first_child.is_some() {
                    merge_stack.push((src_id, added.id));
                }
            }

            // Innerhalb des neuen Unterbaums lokal bis `target_id` propagieren
            let mut cur = dst_parent;
            while cur.is_some() {
                let n = &mut self.nodes[cur.index()];
                n.logical_size = n.logical_size.saturating_add(batch_logical);
                n.allocated_size = n.allocated_size.saturating_add(batch_allocated);
                n.file_count = n.file_count.saturating_add(batch_files);
                n.dir_count = n.dir_count.saturating_add(batch_dirs);
                if cur == target_id {
                    break;
                }
                cur = n.parent;
            }
        }

        // 4. Vorzeichenbehaftetes Delta (neu - alt) ab `target.parent` bis `ROOT` propagieren!
        let new_target = self.nodes[target_id.index()];
        let delta_logical = new_target.logical_size as i64 - old_logical as i64;
        let delta_allocated = new_target.allocated_size as i64 - old_allocated as i64;
        let delta_files = new_target.file_count as i64 - old_files as i64;
        let delta_dirs = new_target.dir_count as i64 - old_dirs as i64;

        if target.parent.is_some() {
            self.propagate_delta(
                target.parent,
                delta_logical,
                delta_allocated,
                delta_files,
                delta_dirs,
            );
        }
        self.bump_generation();

        Ok(RefreshDelta {
            delta_logical,
            delta_allocated,
            delta_files,
            delta_dirs,
            new_nodes_added,
        })
    }

    fn unlink_from_parent(&mut self, id: NodeId) {
        let node = self.nodes[id.index()];
        let parent = node.parent;
        let prev = node.prev_sibling;
        let next = node.next_sibling;

        if prev.is_some() {
            self.nodes[prev.index()].next_sibling = next;
        } else if parent.is_some() {
            self.nodes[parent.index()].first_child = next;
        }

        if next.is_some() {
            self.nodes[next.index()].prev_sibling = prev;
        }

        let n = &mut self.nodes[id.index()];
        n.prev_sibling = NodeId::NONE;
        n.next_sibling = NodeId::NONE;
    }

    /// Reclaimable allocation per disjoint selection root, in input order.
    /// Keep the scan's single owner only when *every* name is selected.
    /// No filesystem calls or per-file memory outside the existing link table.
    pub fn reclaimable_sizes(&self, roots: &[NodeId]) -> Vec<u64> {
        let selected = (roots.len() > 1).then(|| {
            roots
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
        });
        let covered = |mut id: NodeId| {
            while id.is_some() {
                if selected
                    .as_ref()
                    .map_or_else(|| roots.first() == Some(&id), |set| set.contains(&id))
                {
                    return true;
                }
                id = self.nodes[id.index()].parent;
            }
            false
        };
        let mut stack = Vec::new();
        roots
            .iter()
            .map(|&root| {
                let Some(n) = self.get(root).filter(|n| !n.is_deleted()) else {
                    return 0;
                };
                let mut size = n.allocated_size;
                if self.hardlinks.groups.is_empty() || size == 0 {
                    return size;
                }
                stack.push(root);
                while let Some(id) = stack.pop() {
                    let node = &self.nodes[id.index()];
                    if node.is_dir() {
                        stack.extend(
                            self.children(id)
                                .filter(|c| self.nodes[c.index()].allocated_size > 0),
                        );
                    } else if node.is_hardlink_primary() {
                        let key = self.hardlinks.node_to_key[&id];
                        let g = &self.hardlinks.groups[&key];
                        if g.volume_links != g.links.len() as u64
                            || !g.links.iter().all(|&other| other == id || covered(other))
                        {
                            size = size.saturating_sub(node.allocated_size);
                        }
                    }
                }
                size
            })
            .collect()
    }

    /// Names in this scan and the link count on the volume, including unseen names.
    pub fn hardlink_groups(&self) -> impl Iterator<Item = (&[NodeId], u64)> + '_ {
        self.hardlinks
            .groups
            .values()
            .map(|g| (g.links.as_slice(), g.volume_links))
    }

    /// All known names, including groups with only one name inside the scan.
    pub fn hardlink_nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.hardlinks.node_to_key.keys().copied()
    }

    /// Gives the size of every hardlinked file to the link with the smallest path.
    ///
    /// The first link a scan finds carries the size, the others count 0. With several scan
    /// threads "first" depends on timing, so the same tree could show a file's size in another
    /// folder from one scan to the next. Called once after a scan, this makes the result the
    /// same every time. Totals do not change. Cost: only groups with more than one link found.
    pub fn settle_hardlinks(&mut self) {
        let mut moves: Vec<(NodeId, NodeId, u64, u64)> = Vec::new();
        for group in self.hardlinks.groups.values() {
            if group.links.len() < 2 {
                continue;
            }
            let mut best = group.primary;
            for &cand in &group.links {
                if cand != best && self.cmp_paths(cand, best) == std::cmp::Ordering::Less {
                    best = cand;
                }
            }
            if best != group.primary {
                moves.push((
                    group.primary,
                    best,
                    group.logical_size,
                    group.allocated_size,
                ));
            }
        }
        for (old, new, logical, allocated) in moves {
            let key = self.hardlinks.node_to_key[&old];
            if let Some(group) = self.hardlinks.groups.get_mut(&key) {
                group.primary = new;
            }
            let (old_parent, old_ext) = {
                let n = &mut self.nodes[old.index()];
                n.clear_flag(flags::HARDLINK_PRIMARY);
                n.set_flag(flags::HARDLINK_DEDUPED);
                n.logical_size = 0;
                n.allocated_size = 0;
                (n.parent, n.ext_id)
            };
            self.propagate_delta(old_parent, -(logical as i64), -(allocated as i64), 0, 0);
            let (new_parent, new_ext) = {
                let n = &mut self.nodes[new.index()];
                n.clear_flag(flags::HARDLINK_DEDUPED);
                n.set_flag(flags::HARDLINK_PRIMARY);
                n.logical_size = logical;
                n.allocated_size = allocated;
                (n.parent, n.ext_id)
            };
            self.propagate_delta(new_parent, logical as i64, allocated as i64, 0, 0);
            if old_ext != new_ext {
                self.extensions.remove_file(old_ext, logical, allocated);
                self.extensions.add_file(new_ext, logical, allocated);
            }
        }
    }

    /// Compares the full paths of two nodes component by component, without building them.
    fn cmp_paths(&self, a: NodeId, b: NodeId) -> std::cmp::Ordering {
        let chain = |mut id: NodeId| {
            let mut v = Vec::with_capacity(16);
            while id.is_some() && id != NodeId::ROOT {
                v.push(id);
                id = self.nodes[id.index()].parent;
            }
            v.reverse();
            v
        };
        let (ca, cb) = (chain(a), chain(b));
        for (x, y) in ca.iter().zip(cb.iter()) {
            let o = self.name_bytes(*x).cmp(self.name_bytes(*y));
            if o != std::cmp::Ordering::Equal {
                return o;
            }
        }
        ca.len().cmp(&cb.len())
    }

    /// Bereinigt eine gelöschte Hardlink-Referenz. Falls sie Primärträger war und noch
    /// ein lebender Link existiert, überträgt sie die Größe sauber auf den verbleibenden Link.
    fn release_hardlink_on_delete(
        &mut self,
        del_id: NodeId,
        del_node: Node,
        unlinked: bool,
    ) -> Option<(u64, u64)> {
        let key = self.hardlinks.node_to_key.remove(&del_id)?;
        let (was_primary, logical, allocated, new_primary, outside) = {
            let group = self.hardlinks.groups.get_mut(&key)?;
            let outside = group.volume_links > group.links.len() as u64;
            if unlinked {
                group.volume_links = group.volume_links.saturating_sub(1);
            }
            group.links.retain(|&x| x != del_id);
            let was_primary = group.primary == del_id;
            let logical = group.logical_size;
            let allocated = group.allocated_size;
            let new_primary = if was_primary {
                group
                    .links
                    .iter()
                    .copied()
                    .find(|&cand| !self.nodes[cand.index()].is_deleted())
            } else {
                None
            };
            if let Some(np) = new_primary {
                group.primary = np;
            }
            if group.links.is_empty() {
                self.hardlinks.groups.remove(&key);
            }
            (was_primary, logical, allocated, new_primary, outside)
        };

        if !was_primary {
            return None;
        }

        if let Some(np) = new_primary {
            // Primär-Ownership auf lebenden Link übertragen -> Gesamtspeicher bleibt exakt!
            let np_node = &mut self.nodes[np.index()];
            np_node.clear_flag(flags::HARDLINK_DEDUPED);
            np_node.set_flag(flags::HARDLINK_PRIMARY);
            np_node.logical_size = logical;
            np_node.allocated_size = allocated;
            let np_parent = np_node.parent;
            self.propagate_delta(np_parent, logical as i64, allocated as i64, 0, 0);
            Some((logical, allocated))
        } else {
            // Letzter Link gelöscht -> Extension-Stats reduzieren
            self.extensions
                .remove_file(del_node.ext_id, logical, allocated);
            outside.then_some((logical, allocated))
        }
    }

    /// Exakte RAM-Bilanz der Datenstrukturen (für KPI-3).
    pub fn memory_stats(&self) -> MemoryStats {
        let nodes_bytes = self.nodes.len() * std::mem::size_of::<Node>();
        let slab_bytes = self.slab.bytes_used();
        let extensions_bytes = self.extensions.approx_bytes();
        let hardlinks_bytes = self.hardlinks.approx_bytes();
        let total_bytes = nodes_bytes + slab_bytes + extensions_bytes + hardlinks_bytes;
        let total_nodes = self.nodes.len();
        let bytes_per_node = if total_nodes > 0 {
            total_bytes as f64 / total_nodes as f64
        } else {
            0.0
        };
        MemoryStats {
            total_nodes,
            live_nodes: self.live_nodes,
            nodes_bytes,
            slab_bytes,
            extensions_bytes,
            hardlinks_bytes,
            total_bytes,
            bytes_per_node,
        }
    }

    /// Integritätsprüfung für Tests & Verify: prüft, ob alle Elternsummen exakt
    /// der Summe ihrer Kinder entsprechen.
    pub fn verify_invariants(&self) -> Result<(), String> {
        for idx in 0..self.nodes.len() {
            let id = NodeId(idx as u32);
            let node = self.nodes[idx];
            if node.is_deleted() || !node.is_dir() {
                continue;
            }
            let mut sum_logical = 0u64;
            let mut sum_files = 0u32;
            let mut sum_dirs = 0u32;
            let mut sum_child_alloc = 0u64;
            for cid in self.children(id) {
                let cn = self.nodes[cid.index()];
                if cn.is_deleted() {
                    return Err(format!(
                        "gelöschtes Kind {} hängt noch unter {}",
                        cid.0, id.0
                    ));
                }
                if cn.parent != id {
                    return Err(format!("Kind {} hat falschen Parent", cid.0));
                }
                sum_logical += cn.logical_size;
                sum_child_alloc += cn.allocated_size;
                if cn.is_dir() {
                    sum_files += cn.file_count;
                    sum_dirs += cn.dir_count + 1;
                } else {
                    sum_files += 1;
                }
            }
            if node.logical_size != sum_logical {
                return Err(format!(
                    "Node {} logical_size mismatch: stored={} vs children={}",
                    id.0, node.logical_size, sum_logical
                ));
            }
            if node.allocated_size < sum_child_alloc {
                return Err(format!(
                    "Node {} allocated_size ({}) < children ({})",
                    id.0, node.allocated_size, sum_child_alloc
                ));
            }
            if node.file_count != sum_files {
                return Err(format!(
                    "Node {} file_count mismatch: stored={} vs children={}",
                    id.0, node.file_count, sum_files
                ));
            }
            if node.dir_count != sum_dirs {
                return Err(format!(
                    "Node {} dir_count mismatch: stored={} vs children={}",
                    id.0, node.dir_count, sum_dirs
                ));
            }
        }
        Ok(())
    }
}

/// Iterator über alle lebenden Kinder eines Ordners.
pub struct ChildrenIter<'a> {
    store: &'a TreeStore,
    next: NodeId,
}

impl<'a> Iterator for ChildrenIter<'a> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while self.next.is_some() {
            let id = self.next;
            let node = &self.store.nodes[id.index()];
            self.next = node.next_sibling;
            if !node.is_deleted() {
                return Some(id);
            }
        }
        None
    }
}

#[inline]
fn apply_signed_u64(val: u64, delta: i64) -> u64 {
    if delta >= 0 {
        val.saturating_add(delta as u64)
    } else {
        val.saturating_sub(delta.unsigned_abs())
    }
}

#[inline]
fn apply_signed_u32(val: u32, delta: i64) -> u32 {
    if delta >= 0 {
        val.saturating_add(delta as u32)
    } else {
        val.saturating_sub(delta.unsigned_abs() as u32)
    }
}

fn root_display_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

#[cfg(unix)]
fn bytes_to_os_str(bytes: &[u8]) -> &OsStr {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes)
}

#[cfg(not(unix))]
fn bytes_to_os_str(bytes: &[u8]) -> &OsStr {
    OsStr::new(std::str::from_utf8(bytes).unwrap_or("?"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settle_hardlinks_gives_size_to_smallest_path() {
        let mut store = TreeStore::new(PathBuf::from("/r"), 0, 0);
        let spec = |name: &'static [u8], is_dir: bool| EntrySpec {
            name,
            is_dir,
            is_symlink: false,
            has_error: false,
            logical_size: if is_dir { 0 } else { 5000 },
            allocated_size: if is_dir { 0 } else { 8192 },
            mtime_secs: 0,
            dev: 1,
            ino: if is_dir { 0 } else { 77 },
            nlink: if is_dir { 1 } else { 2 },
        };
        let add = |store: &mut TreeStore, parent: NodeId, name, is_dir| {
            let e = store.add_entry_unpropagated(parent, spec(name, is_dir));
            store.propagate_delta(
                parent,
                e.counted_logical as i64,
                e.counted_allocated as i64,
                e.counted_files as i64,
                e.counted_dirs as i64,
            );
            e.id
        };
        // "z" is read first and carries the size; "a" sorts first.
        let z = add(&mut store, NodeId::ROOT, b"z", true);
        let a = add(&mut store, NodeId::ROOT, b"a", true);
        let fz = add(&mut store, z, b"photo.jpg", false);
        let fa = add(&mut store, a, b"photo.jpg", false);
        assert_eq!(store.get(z).unwrap().allocated_size, 8192);
        assert_eq!(store.get(a).unwrap().allocated_size, 0);

        store.settle_hardlinks();
        assert_eq!(store.get(a).unwrap().allocated_size, 8192);
        assert_eq!(store.get(a).unwrap().logical_size, 5000);
        assert_eq!(store.get(z).unwrap().allocated_size, 0);
        assert!(store.get(fa).unwrap().is_hardlink_primary());
        assert!(store.get(fz).unwrap().is_hardlink_deduped());
        assert_eq!(store.root().allocated_size, 8192);
        assert_eq!(store.root().file_count, 2);

        // Again: nothing moves.
        store.settle_hardlinks();
        assert_eq!(store.get(a).unwrap().allocated_size, 8192);
        assert_eq!(store.root().allocated_size, 8192);
    }

    #[test]
    fn arena_delete_and_hardlink_transfer() {
        let mut store = TreeStore::new(PathBuf::from("/tmp/root"), 4096, 0);
        let d1 = store.add_entry_unpropagated(
            NodeId::ROOT,
            EntrySpec {
                name: b"dir1",
                is_dir: true,
                is_symlink: false,
                has_error: false,
                logical_size: 0,
                allocated_size: 4096,
                mtime_secs: 0,
                dev: 1,
                ino: 10,
                nlink: 2,
            },
        );
        store.propagate_delta(
            NodeId::ROOT,
            d1.counted_logical as i64,
            d1.counted_allocated as i64,
            d1.counted_files as i64,
            d1.counted_dirs as i64,
        );

        let d2 = store.add_entry_unpropagated(
            NodeId::ROOT,
            EntrySpec {
                name: b"dir2",
                is_dir: true,
                is_symlink: false,
                has_error: false,
                logical_size: 0,
                allocated_size: 4096,
                mtime_secs: 0,
                dev: 1,
                ino: 11,
                nlink: 2,
            },
        );
        store.propagate_delta(
            NodeId::ROOT,
            d2.counted_logical as i64,
            d2.counted_allocated as i64,
            d2.counted_files as i64,
            d2.counted_dirs as i64,
        );

        // Hardlink 1 in dir1 (primär)
        let f1 = store.add_entry_unpropagated(
            d1.id,
            EntrySpec {
                name: b"big.bin",
                is_dir: false,
                is_symlink: false,
                has_error: false,
                logical_size: 10_000,
                allocated_size: 12_288,
                mtime_secs: 0,
                dev: 1,
                ino: 999,
                nlink: 2,
            },
        );
        store.propagate_delta(
            d1.id,
            f1.counted_logical as i64,
            f1.counted_allocated as i64,
            f1.counted_files as i64,
            0,
        );

        // Hardlink 2 in dir2 (dedupliziert)
        let f2 = store.add_entry_unpropagated(
            d2.id,
            EntrySpec {
                name: b"big_link.bin",
                is_dir: false,
                is_symlink: false,
                has_error: false,
                logical_size: 10_000,
                allocated_size: 12_288,
                mtime_secs: 0,
                dev: 1,
                ino: 999,
                nlink: 2,
            },
        );
        store.propagate_delta(
            d2.id,
            f2.counted_logical as i64,
            f2.counted_allocated as i64,
            f2.counted_files as i64,
            0,
        );

        assert_eq!(store.root().logical_size, 10_000);
        assert_eq!(store.get(d1.id).unwrap().logical_size, 10_000);
        assert_eq!(store.get(d2.id).unwrap().logical_size, 0);
        store.verify_invariants().unwrap();

        // Primärlink in dir1 löschen -> Ownership muss automatisch auf dir2/big_link.bin übergehen!
        let delta = store.delete_subtree(f1.id).unwrap();
        assert_eq!(delta.freed_logical, 0);
        assert_eq!(store.root().logical_size, 10_000);
        assert_eq!(store.get(d1.id).unwrap().logical_size, 0);
        assert_eq!(store.get(d2.id).unwrap().logical_size, 10_000);
        store.verify_invariants().unwrap();

        // Jetzt den letzten verbleibenden Link löschen -> Speicher wird real frei!
        let delta2 = store.delete_subtree(f2.id).unwrap();
        assert_eq!(delta2.freed_logical, 10_000);
        assert_eq!(store.root().logical_size, 0);
        store.verify_invariants().unwrap();
    }
}
