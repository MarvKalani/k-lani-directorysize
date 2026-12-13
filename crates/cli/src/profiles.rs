//! Text view of the same read-only report as the desktop. No writes or action IDs.
use dirsize_analysis::{
    duplicates::Progress,
    profiles::{Detection, Profile, ALL},
};
use dirsize_core::{
    cleanup::{self, scope::Scope, Risk},
    exclude, TreeStore,
};
use std::path::Path;

pub fn run(args: &[String]) -> Result<(), String> {
    let [path, options @ ..] = args else {
        return Err(
            "profiles PATH [--deep] [--only dev,ai,photos,video,general,disks,logs] [--paths]"
                .into(),
        );
    };
    let (mut deep, mut paths, mut only) = (false, false, None);
    let mut args = options.iter();
    while let Some(k) = args.next() {
        match k.as_str() {
            "--deep" => deep = true,
            "--paths" => paths = true,
            "--only" if only.is_none() => {
                let mut selected = Vec::new();
                for name in args.next().ok_or("missing profile list")?.split(',') {
                    let kind = ALL
                        .iter()
                        .find(|p| p.id() == name)
                        .ok_or_else(|| format!("unknown profile {name}"))?;
                    if !selected.contains(kind) {
                        selected.push(*kind);
                    }
                }
                only = Some(selected);
            }
            _ => return Err(format!("invalid option {k}")),
        }
    }
    let path = Path::new(path).canonicalize().map_err(|e| e.to_string())?;
    let excludes = exclude::load_from_settings();
    let ignored = cleanup::load_ignored();
    let scan = dirsize_scanner::scan_path(
        &path,
        &dirsize_scanner::ScanOptions {
            exclude: std::sync::Arc::new(exclude::ExcludeSet::new(&excludes)),
            ..Default::default()
        },
    )?;
    let store = &scan.store;
    let area = Scope::build(store, &excludes, &ignored, true);
    if area.blocked_root {
        return Err("scope protected or excluded".into());
    }
    let start = std::time::Instant::now();
    let detection = Detection::new(store, &area);
    println!(
        "scan_ms={} detect_ms={} errors={} unclassified_bytes={}",
        scan.elapsed.as_millis(),
        start.elapsed().as_millis(),
        scan.errors,
        detection.unclassified
    );
    let config = dirsize_core::settings_conf_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let hidden = dirsize_analysis::profiles::ignored(&config);
    let selected = only.unwrap_or_else(|| {
        ALL.into_iter()
            .filter(|p| detection.stats[p].detected && !hidden.contains(p))
            .collect()
    });
    for kind in &selected {
        summary(*kind, &detection, store, paths);
    }
    if !deep {
        return Ok(());
    }
    let job = detection
        .prepare(store, &area, &selected)
        .map_err(|e| e.to_string())?;
    println!("deep read-only steps={}", job.steps);
    let report = job.run(&Progress::default()).map_err(|e| e.to_string())?;
    for (kind, out) in report {
        println!("result {} compared={} skipped={} copies={} duplicate_groups={} redundant_bytes={} review_pairs_or_families={}",kind.id(),out.comparisons,out.skipped,out.copies.iter().map(|g|g.paths.len()-1).sum::<usize>(),out.copies.len(),out.redundant(),out.related);
        if paths {
            for group in &out.copies {
                println!("  group {} B", group.bytes);
                for f in &group.paths {
                    show(f);
                }
            }
        }
        if kind == Profile::Dev {
            println!("  unverified_or_busy_caches={}", out.busy_caches);
            for risk in [Risk::Low, Risk::Rebuild, Risk::Review, Risk::Protected] {
                let caches: Vec<_> = out.caches.iter().filter(|c| c.risk == risk).collect();
                println!(
                    "  incremental {:?} count={} bytes={}",
                    risk,
                    caches.len(),
                    caches.iter().map(|c| c.bytes).sum::<u64>()
                );
                if paths {
                    for c in caches {
                        print!("  {}", c.bytes);
                        show(&c.path);
                    }
                }
            }
        }
        if kind == Profile::General {
            println!("  older_installers={}", out.older.len());
            if paths {
                for (old, new) in &out.older {
                    show(old);
                    show(new);
                }
            }
        }
        if kind == Profile::Disks {
            println!(
                "  images={} logical_bytes={} allocated_bytes={} open={}",
                out.disks.len(),
                out.disks.iter().map(|d| d.logical).sum::<u64>(),
                out.disks.iter().map(|d| d.bytes).sum::<u64>(),
                out.disks.iter().filter(|d| d.open).count()
            );
            if paths {
                for disk in &out.disks {
                    print!("  disk {} {}", disk.bytes, disk.logical);
                    show(&disk.path);
                }
            }
        }
        if kind == Profile::Logs {
            let logs = &out.logs;
            println!("  observation_seconds={}", out.observed_secs);
            for (name, test) in [
                ("rotated", 0),
                ("modified_24h", 1),
                ("unchanged_30d", 2),
                ("open", 3),
                ("grew", 4),
                ("debug_name", 5),
                ("worth_checking", 6),
            ] {
                let rows: Vec<_> = logs
                    .iter()
                    .filter(|r| match test {
                        0 => r.rotated,
                        1 => r.age_days == Some(0),
                        2 => r.age_days.is_some_and(|d| d >= 30),
                        3 => r.open,
                        4 => r.growth > 0,
                        5 => r.debug_hint(),
                        _ => r.worth_checking(),
                    })
                    .collect();
                println!(
                    "  {} count={} bytes={} growth={}",
                    name,
                    rows.len(),
                    rows.iter().map(|l| l.bytes).sum::<u64>(),
                    rows.iter().map(|l| l.growth).sum::<u64>()
                );
            }
            if paths {
                for l in logs {
                    print!(
                        "  log bytes={} age={:?} open={} rotated={} growth={}",
                        l.bytes, l.age_days, l.open, l.rotated, l.growth
                    );
                    show(&l.path);
                }
            }
        }
        println!("  {}", kind.advice(false));
    }
    Ok(())
}
fn summary(kind: Profile, d: &Detection, store: &TreeStore, paths: bool) {
    let s = &d.stats[&kind];
    println!(
        "profile {} confidence={} files={} bytes={} markers={}",
        kind.id(),
        if s.strong {
            "strong"
        } else if s.detected {
            "possible"
        } else {
            "manual"
        },
        s.files,
        s.bytes,
        s.markers
    );
    for (part, b) in s.evidence() {
        println!("  {:?} files={} bytes={}", part, b.count, b.bytes);
        if paths {
            if let Some((size, id)) = b.largest {
                print!("  largest {}", size);
                show(&store.full_path(id));
            }
        }
    }
}
fn show(p: &Path) {
    println!(
        "  {}",
        dirsize_core::sanitize_terminal_text(&p.to_string_lossy())
    );
}
