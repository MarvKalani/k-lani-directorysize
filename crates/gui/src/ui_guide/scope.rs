use super::*;
pub(super) use dirsize_core::cleanup::scope::Scope;
pub(super) fn build(store: &TreeStore, settings: &AppSettings) -> Scope {
    Scope::build(
        store,
        &settings.scan_excludes,
        &settings.cleanup_ignored,
        settings.hide_managed_cleanup,
    )
}
pub(super) fn current(scope: &Scope, settings: &AppSettings) -> bool {
    scope.current(
        &settings.scan_excludes,
        &settings.cleanup_ignored,
        settings.hide_managed_cleanup,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::{
        exclude::{ExcludeEntry, ExcludeKind},
        temp_dir::TempDir,
    };
    use std::fs;

    #[test]
    fn hidden_descendants_are_subtracted_once_and_never_fill_the_top_list() {
        let d = TempDir::new().unwrap();
        let base = d.path();
        for (path, size) in [
            ("mixed/visible.jpg", 8192),
            ("mixed/omit/large.jpg", 262144),
            ("mixed/.git/blob", 131072),
            ("all-hidden/.ssh/key", 32768),
            ("manual/large.bin", 65536),
            ("pagefile.sys", 16384),
            ("nested/steamapps/name", 65536),
        ] {
            let p = base.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, vec![42u8; size]).unwrap();
        }
        let store = dirsize_scanner::scan_path(base, &Default::default())
            .unwrap()
            .store;
        let id = |name: &str| store.find_node_by_path(&base.join(name)).unwrap();
        let before = store.root().allocated_size;
        let mut settings = AppSettings::default();
        settings
            .scan_excludes
            .push(ExcludeEntry::new(ExcludeKind::Manual, "om*").unwrap());
        settings.cleanup_ignored.push(base.join("manual"));
        let view = build(&store, &settings);
        for p in [
            "mixed/omit",
            "mixed/omit/large.jpg",
            "mixed/.git",
            "all-hidden",
            "manual/large.bin",
            "pagefile.sys",
            "nested",
        ] {
            assert!(!view.contains(id(p)), "{p}");
        }
        let mut top = overview::Overview::default();
        top.files = true;
        top.update(&store, NodeId::ROOT, &view, 0);
        assert_eq!(top.rows, [id("mixed/visible.jpg")]);
        // The size limit hides it, but the sum still names it.
        let (bytes, files) = view.totals(&store, NodeId::ROOT);
        top.update(&store, NodeId::ROOT, &view, bytes + 1);
        assert!(top.rows.is_empty());
        assert_eq!((top.rest.entries, top.rest.bytes), (files as u64, bytes));
        assert!(!view.complete(id("mixed")));
        let expected = store.get(id("mixed")).unwrap().allocated_size
            - store.get(id("mixed/omit")).unwrap().allocated_size
            - store.get(id("mixed/.git")).unwrap().allocated_size;
        assert_eq!(view.totals(&store, id("mixed")), (expected, 1));
        assert_eq!(view.totals(&store, NodeId::ROOT).1, 1);
        assert_eq!(store.root().allocated_size, before);
        settings.cleanup_ignored.clear();
        assert!(!current(&view, &settings));
        assert!(build(&store, &settings).contains(id("manual/large.bin")));
        settings.cleanup_ignored.push(base.to_path_buf());
        assert!(build(&store, &settings).blocked_root);
    }

    #[cfg(unix)]
    #[test]
    fn file_with_an_excluded_alias_does_not_inflate_savings() {
        let tmp = TempDir::new().unwrap();
        let d = tmp.path();
        fs::create_dir(d.join("keep")).unwrap();
        fs::write(d.join("visible"), vec![2u8; 65536]).unwrap();
        fs::hard_link(d.join("visible"), d.join("keep/link")).unwrap();
        let store = dirsize_scanner::scan_path(d, &Default::default())
            .unwrap()
            .store;
        let mut settings = AppSettings::default();
        settings.cleanup_ignored.push(d.join("keep"));
        let view = build(&store, &settings);
        assert_eq!(view.totals(&store, NodeId::ROOT), (0, 0));
    }

    #[test]
    fn operating_system_roots_are_hidden_by_default() {
        use dirsize_core::cleanup::scope::system;
        use std::path::Path;

        #[cfg(unix)]
        {
            assert!(system(Path::new("/usr/lib")));
            assert!(!system(Path::new("/home/test/Windows")));
        }
        assert!(system(Path::new(r"C:\Windows\System32")));
        assert!(system(Path::new("C:/Windows/System32")));
        assert!(system(Path::new(r"C:\Program Files\Vendor")));
        assert!(!system(Path::new(r"C:\Users\test\Windows")));
        assert!(!system(Path::new(r"C:\Program Files Backup\Vendor")));
    }
}
