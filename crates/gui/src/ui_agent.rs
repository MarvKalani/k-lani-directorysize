//! Prepare a scoped stdio connection. Never start a provider or send a path automatically.
use super::*;
mod direct;
use dirsize_core::json::Json;

#[derive(Default)]
pub(super) struct Agent {
    pub direct: direct::Direct,
    root: Option<PathBuf>,
    cargo: bool,
}

fn config(exe: &str, root: &str, cargo: bool) -> String {
    let mut args = vec![Json::str("mcp"), Json::str("--root"), Json::str(root)];
    if cargo {
        args.push(Json::str("--allow-cargo-trash"));
    }
    let server = Json::obj(vec![("command", Json::str(exe)), ("args", Json::Arr(args))]);
    Json::obj(vec![(
        "mcpServers",
        Json::obj(vec![("directorysize", server)]),
    )])
    .to_string_compact()
}

impl Agent {
    pub fn show(&mut self, ui: &mut egui::Ui, root: Option<PathBuf>, lang: Lang) {
        if self.root != root {
            self.direct = Default::default();
            self.root = root;
            self.cargo = false;
        }
        let Some(root) = self.root.as_deref() else {
            return;
        };
        ui.collapsing(lang.text("KI-Assistent verbinden (MCP)","Connect an AI assistant (MCP)"),|ui|{
            ui.label(root.display().to_string());
            ui.label(lang.text("Konfiguration in deinen MCP-Client einfügen. Der Client kann Pfade und Größen an seinen Anbieter senden. Laufwerksübersicht bleibt sichtbar. Keine automatische Verbindung.",
            "Paste this setup into your MCP client. It may send paths and sizes to its provider. Drive inventory remains visible. No automatic connection."));
            let exe=std::env::current_exe().ok().map(|p|p.with_file_name(if cfg!(windows){"k-dirsize.exe"}else{"k-dirsize"}));
            let (Some(exe),Some(path))=(exe.as_deref().filter(|p|p.is_file()).and_then(|p|p.to_str()),root.to_str()) else{
                ui.label(lang.text("Lokale CLI neben der App oder darstellbarer Pfad fehlt.","Missing companion CLI or unsupported path."));
                return;
            };
            ui.checkbox(&mut self.cargo,lang.text("Der KI erlauben, inaktive Rust-Compiler-Caches (ab 24 h) in diesem Bereich in den Papierkorb zu verschieben",
                "Allow the agent to trash idle Rust compiler caches (24 h or older) in this scope"));
            if self.cargo {ui.strong(lang.text("Gilt für alle passenden Ordner im Bereich, bis du die Konfiguration entfernst und den Client neu startest. Keine Einzelfreigabe. Kein endgültiges Löschen.",
                "Applies to all eligible folders in scope until you remove the configuration and restart the client. No per-item consent. No permanent deletion."));}
            ui.horizontal_wrapped(|ui|{
                if ui.button(lang.text("MCP-Konfiguration kopieren","Copy MCP setup")).clicked(){
                    ui.ctx().copy_text(config(exe,path,self.cargo));
                }
                if ui.button(lang.text("Auftrag kopieren","Copy request")).clicked(){
                    let root=Json::str(path).to_string_compact();
                    let instruction=if self.cargo {
                        lang.text("Prüfe mit cleanup nur risikoarme Rust-Compiler-Caches. Verwende nur geprüfte Plan-IDs, nenne Ausnahmen, verschiebe die passenden Kandidaten in den Papierkorb und zeige den Beleg.",
                        "Preview only low-risk Rust incremental caches with cleanup. Use only reviewed plan IDs, list exceptions, trash eligible candidates and report the receipt.")
                    }else{
                        lang.text("Erkläre die größten Speicherverbraucher und Risiken mit cleanup kind=suggestions. Nichts verändern.",
                        "Explain large items and risks with cleanup kind=suggestions. Change nothing.")
                    };
                    ui.ctx().copy_text(format!("DirectorySize MCP · root = {root}\n{instruction}"));
                }
            });
        });
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn setup_is_scoped_and_read_only_by_default() {
        let path = "/folder with \"quotes\"";
        let cfg = super::config("/local/cli", path, false);
        assert!(dirsize_core::json::parse(&cfg).is_ok());
        assert!(!cfg.contains("--allow"));
        assert!(super::config("/local/cli", path, true).contains("--allow-cargo-trash"));
    }
}
