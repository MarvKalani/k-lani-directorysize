//! Optional daily reference points. Keep only a scope digest, UTC day and profile totals.
use super::*;

fn key(store: &TreeStore, settings: &AppSettings) -> String {
    let mut keys = dirsize_analysis::history::scan_scope(
        &ScanOptions {
            one_file_system: settings.one_file_system,
            skip_pseudo_fs: settings.skip_pseudo_fs,
            ..Default::default()
        },
        &settings.scan_excludes,
    );
    keys.sort();
    let mut ignored = settings.cleanup_ignored.clone();
    ignored.sort();
    let data = format!(
        "profiles1 {:?} {:?} {:?} {}",
        store.root_path(),
        keys,
        ignored,
        settings.hide_managed_cleanup
    );
    let digest = dirsize_core::update::sha512(data.as_bytes());
    format!(
        "{:032x}",
        u128::from_be_bytes(digest[..16].try_into().unwrap())
    )
}
fn point(row: &str, scope: &str) -> Option<(u64, [u64; ALL.len()])> {
    let mut fields = row.split_ascii_whitespace();
    if fields.next()? != scope {
        return None;
    }
    let date = fields.next()?.parse().ok()?;
    let mut totals = [0; ALL.len()];
    for n in &mut totals {
        *n = fields.next()?.parse().ok()?;
    }
    fields.next().is_none().then_some((date, totals))
}

pub(super) fn show(
    ui: &mut egui::Ui,
    store: &TreeStore,
    settings: &mut AppSettings,
    d: &Detection,
    errors: u64,
) -> bool {
    let l = settings.lang;
    let mut changed = false;
    ui.collapsing(l.text("Entwicklung der letzten 30 Tage","Changes in the last 30 days"),|ui|{
        ui.label(l.text("Vergleiche diesen Scan mit dem ältesten gemerkten Stand im Zeitraum. Nur Größen, Tag und eine Bereichskennung werden lokal gespeichert.","Compare with the earliest saved scan in this period. Only sizes, day and a scope identifier are saved locally."));
        if errors>0{ui.colored_label(ui.visuals().warn_fg_color,l.text("Unvollständiger Scan · Vergleiche können durch fehlende Daten abweichen.","Incomplete scan · missing data can affect comparisons."));}
        let scope=key(store,settings);
        let today=dirsize_core::cleanup::history::day();
        let data=&mut settings.usage_baselines;
        let points=data.iter().filter_map(|s|point(s,&scope));
        if let Some((date,values))=points.filter(|(day,_)|*day<=today && today-day<=30).min_by_key(|(day,_)|*day){
            ui.strong(format!("{} {}",l.text("Vergleich mit","Compared with"),dirsize_core::format_iso_date_utc((date*86400) as i64)));
            for (p,value) in ALL.iter().zip(values){
                let current=d.stats[p].bytes;
                if value==current{continue}
                let sign=if current>value{"+"}else{"−"};
                ui.label(format!("{}   {sign}{}",p.label(l==Lang::De),format_size_locale(current.abs_diff(value),settings.size_unit_style,l)));
            }
        }else{ui.weak(l.text("Noch kein Vergleichswert für diesen Scanbereich.","No saved baseline in this scope yet."));}
        ui.horizontal_wrapped(|ui|{
            if ui.button(l.text("Heutigen Stand merken","Save today's totals")).clicked(){
                data.retain(|row|point(row,&scope).is_none_or(|(day,_)|day!=today));
                let totals=ALL.iter().map(|p|d.stats[p].bytes.to_string()).collect::<Vec<_>>().join(" ");
                data.insert(0,format!("{scope} {today} {totals}"));
                data.truncate(100);changed=true;
            }
            if !data.is_empty() && ui.button(l.text("Alle Profilvergleichswerte vergessen","Forget all profile baselines")).clicked(){data.clear();changed=true;}
        });
    });
    changed
}
#[test]
fn baselines_never_mix_scopes_or_accept_short_records() {
    let row = "scope 5 1 2 3 4 5 6 7";
    assert!(point(row, "other").is_none());
    assert!(point(&row[..row.len() - 2], "scope").is_none());
    assert_eq!(point(row, "scope").unwrap().1[6], 7);
}
