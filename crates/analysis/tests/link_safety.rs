use dirsize_analysis::duplicates::{
    self,
    hardlinks::{backup, Destination, Recovery},
    integrity::History,
    protection::{self, Protected},
    Action, Progress,
};
use dirsize_core::{snapshot::file_info, temp_dir::TempDir};
use std::fs;

#[test]
fn shared_permissions_exclusions_and_independent_recovery() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    // Isolate both configuration and the permission journal in this test binary.
    dirsize_core::set_app_storage_directory(root.to_owned());
    let app = root.join("app");
    let dest = root.join("restore");
    fs::create_dir(&app).unwrap();
    fs::create_dir(&dest).unwrap();
    let a = app.join("zip.dll");
    let b = root.join("zip.dll");
    fs::write(&a, b"0.1.0").unwrap();
    fs::write(&b, b"0.1.0").unwrap();
    let config = root.join("settings.conf");
    fs::write(
        &config,
        format!(
            "hardlink_ignore={}\n",
            dirsize_core::json::Json::str(app.to_str().unwrap()).to_string_compact()
        ),
    )
    .unwrap();
    for action in [Action::Hardlink, Action::Clone] {
        assert!(duplicates::dedupe(&a, &b, action, true)
            .unwrap_err()
            .to_string()
            .contains("Excluded folder"));
        assert!(duplicates::dedupe(&b, &a, action, true).is_err());
    }
    #[cfg(unix)]
    {
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&app, &alias).unwrap();
        assert!(
            duplicates::dedupe(&alias.join("zip.dll"), &b, Action::Hardlink, true)
                .unwrap_err()
                .to_string()
                .contains("Excluded folder")
        );
    }
    fs::write(&config, "").unwrap();
    fs::remove_file(&b).unwrap();
    fs::hard_link(&a, &b).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&a, fs::Permissions::from_mode(0o764)).unwrap();
    }
    let before = fs::metadata(&a).unwrap().permissions();
    let info = file_info(&a).unwrap();
    let progress = Progress::default();
    History::load().remember(&a, &info, &progress).unwrap();
    let saved = backup(&a, &info, &Destination::new(root).unwrap(), &progress).unwrap();
    protection::write_protection(&a, &info, None).unwrap();
    let protected = file_info(&b).unwrap();
    for p in [&a, &b] {
        assert!(p.metadata().unwrap().permissions().readonly());
        #[cfg(unix)]
        if unsafe { libc::geteuid() } != 0 {
            assert!(fs::write(p, b"1.0.0").is_err());
        }
        #[cfg(windows)]
        assert!(fs::write(p, b"1.0.0").is_err());
    }
    let mode = Protected::load().original_mode(&protected).unwrap();
    assert!(protection::write_protection(&b, &protected, Some(mode ^ 1)).is_err());
    protection::write_protection(&b, &protected, Some(mode)).unwrap();
    assert_eq!(before, a.metadata().unwrap().permissions());
    assert!(protection::write_protection(&b, &protected, Some(mode)).is_err());
    fs::write(&b, b"1.0.0").unwrap();
    let info = file_info(&a).unwrap();
    let prepare = || Recovery::prepare(&a, &info, root, Destination::new(&dest).unwrap()).unwrap();
    let plan = prepare();
    fs::write(plan.output(), b"keep").unwrap();
    assert!(plan.apply(&progress).is_err());
    assert_eq!(fs::read(plan.output()).unwrap(), b"keep");
    fs::remove_file(plan.output()).unwrap();
    prepare().apply(&progress).unwrap();
    assert_eq!(fs::read(plan.output()).unwrap(), b"0.1.0");
    assert_eq!(fs::read(&a).unwrap(), b"1.0.0");
    assert_eq!(file_info(&a).unwrap(), file_info(&b).unwrap());
    assert_eq!(file_info(plan.output()).unwrap().links, 1);
    fs::remove_file(plan.output()).unwrap();
    fs::write(&saved, b"fake").unwrap();
    assert!(prepare().apply(&progress).is_err());
    // A forged matching sidecar still cannot change the recorded baseline.
    let digest = dirsize_core::update::sha512(b"fake")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    fs::write(
        saved.with_file_name("SHA512SUMS"),
        format!("{digest}  zip.dll\n"),
    )
    .unwrap();
    assert!(prepare()
        .apply(&progress)
        .unwrap_err()
        .to_string()
        .contains("differs from reference"));
    assert!(!plan.output().exists());
}
