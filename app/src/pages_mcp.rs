//! Preferences > AI (MCP)

use eframe::egui::{self, RichText};

use crate::settings::McpAccess;
use crate::{ui, App};

fn level_text(a: McpAccess) -> (&'static str, &'static str) {
    match a {
        McpAccess::Off => (crate::i18n::trs("Off"), ""),
        McpAccess::Read => (crate::i18n::trs("Read"), crate::i18n::trs("Projects, services, logs and recent requests. Nothing is changed.")),
        McpAccess::Control => (
            crate::i18n::trs("Read and control"),
            crate::i18n::trs("Also start, stop and restart services and projects, reload Nginx, turn Xdebug on or off, and read database connection details."),
        ),
        McpAccess::Projects => {
            (crate::i18n::trs("Read, control and projects"), crate::i18n::trs("Also add projects and change their aliases, PHP version and SSL."))
        }
    }
}

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "localwi".into())
}

pub fn setups(exe: &str) -> Vec<(&'static str, &'static str, String)> {
    let cmd = serde_json::to_string(exe).unwrap_or_default();
    vec![
        ("Claude Code", "Run in a terminal", format!("claude mcp add --scope user localwi -- \"{exe}\" --mcp")),
        (
            "Cursor, Claude Desktop, Windsurf",
            "~/.cursor/mcp.json, claude_desktop_config.json",
            format!("{{\n  \"mcpServers\": {{\n    \"localwi\": {{\n      \"command\": {cmd},\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}\n"),
        ),
        (
            "VS Code",
            ".vscode/mcp.json",
            format!("{{\n  \"servers\": {{\n    \"localwi\": {{\n      \"type\": \"stdio\",\n      \"command\": {cmd},\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}\n"),
        ),
    ]
}

impl App {
    pub(crate) fn mcp_card(&mut self, ui: &mut egui::Ui) {
        let mut copied: Option<&'static str> = None;
        if let Some(d) = self.prefs.as_mut() {
            ui::card(ui, |ui| {
                ui::section(ui, "AI tools (MCP)");
                ui.horizontal(|ui| {
                    if ui::toggle(ui, d.mcp_enabled).clicked() {
                        d.mcp_enabled = !d.mcp_enabled;
                    }
                    ui.label(RichText::new(if d.mcp_enabled { crate::i18n::trs("On") } else { crate::i18n::trs("Off") }).family(ui::semibold()));
                    ui.label(ui::muted(if d.mcp_enabled {
                        crate::i18n::trs("AI clients set up with Localwi can use it, as allowed below.")
                    } else {
                        crate::i18n::trs(
                            "Localwi answers no AI client, whatever the client's or a project's configuration says: no tools, no control channel, and it is never opened by one.",
                        )
                    }));
                });
            });
            ui.add_space(ui::S4);
            ui::card(ui, |ui| {
                ui::section(ui, "What AI tools may do");
                ui.label(ui::muted(
                    "AI assistants (Claude Code, Cursor, VS Code...) use Localwi through MCP. They never approve a Procfile, run other commands, or delete projects, folders or versions; what they do shows in Activity.",
                ));
                ui.add_space(ui::S2);
                ui.add_enabled_ui(d.mcp_enabled, |ui| {
                    for a in McpAccess::ALL.into_iter().filter(|a| *a != McpAccess::Off) {
                        let (name, what) = level_text(a);
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut d.mcp_access, a, RichText::new(name).family(ui::semibold()));
                            ui.label(ui::muted(what));
                        });
                    }
                });
            });
        }
        ui.add_space(ui::S4);
        let exe = exe();
        ui::card(ui, |ui| {
            ui::section(ui, "Set up an AI client");
            ui.label(ui::muted("Add Localwi to the client once; it starts Localwi's MCP server by itself."));
            ui.add_space(ui::S2);
            for (client, place, text) in setups(&exe) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(client).family(ui::semibold()));
                    ui.label(ui::muted(place));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui::secondary(ui, "Copy").clicked() {
                            ui.ctx().copy_text(text.clone());
                            copied = Some(client);
                        }
                    });
                });
                ui.label(RichText::new(text.trim_end()).monospace().size(12.0));
                ui.add_space(ui::S3);
            }
        });
        if let Some(c) = copied {
            self.notify(crate::trf!("Copied the setup for {client}.", client = c));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn setups_are_valid_json_with_the_exe() {
        let exe = r#"C:\Program Files\Localwi "x"\localwi.exe"#;
        for (_, _, text) in super::setups(exe).into_iter().skip(1) {
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            let server = v.get("mcpServers").or(v.get("servers")).unwrap()["localwi"].clone();
            assert_eq!(server["command"], exe);
            assert_eq!(server["args"][0], "--mcp");
        }
    }
}
