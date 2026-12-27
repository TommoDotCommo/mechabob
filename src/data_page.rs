//! What MechaBob knows, where it comes from and what it keeps.
use super::*;
use mechabob::{copies, data::Checked};

/// When the card file was written.
pub(super) fn cards_stamp(root: &Path) -> Option<std::time::SystemTime> {
    let file = fs::metadata(root.join("cards-rust.json"));
    file.and_then(|m| m.modified()).ok()
}
/// "19 Dec" for 2026-12-19.
fn day(date: &str) -> String {
    let long = when(&format!("{date} 00:00"));
    long.split(',').next().unwrap_or(date).to_owned()
}
/// "3 games, 14 MB".
fn stock((games, bytes): (usize, u64)) -> String {
    let s = if games == 1 { "" } else { "s" };
    format!("{games} game{s}, {} MB", bytes.div_ceil(1_000_000))
}
fn light(ui: &mut Panel, color: Color, text: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(12., 24.), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 5., color);
        ui.label(Text::new(text).size(16.).color(CREAM))
    })
    .inner
}
impl Desk {
    pub(super) fn data_panel(&mut self, ui: &mut Panel) {
        let pool = self.cat.cards.values().filter(|d| d.is_pool_minion);
        metrics(
            ui,
            &[
                ("Matches", self.records.len().to_string()),
                ("Minions in the pool", pool.count().to_string()),
                ("Builds", self.cat.builds.len().to_string()),
                ("Cards", self.cat.cards.len().to_string()),
            ],
        );
        ui.add_space(8.);
        group(ui, |ui| {
            self.update_section(ui);
            self.switches(ui);
        });
        group(ui, |ui| self.cards_section(ui));
        group(ui, |ui| self.games_section(ui));
        group(ui, |ui| self.habits(ui));
        self.win_model(ui);
        ui.add_space(8.);
        section(ui, "Technical details", |ui| self.details(ui));
    }
    fn switches(&mut self, ui: &mut Panel) {
        let off = self.root.join("updates-off");
        let mut on = !off.exists();
        if tick(
            ui,
            &mut on,
            "Look for new cards and versions once a day at launch",
        ) {
            let done = if on {
                fs::remove_file(off)
            } else {
                fs::write(off, [])
            };
            if let Err(e) = done {
                self.status = e.to_string()
            }
        }
        let (file, script) = mechabob::setup::LAUNCHER;
        let startup = mechabob::setup::startup_folder()
            .unwrap_or_default()
            .join(file);
        let mut boot = fs::read_to_string(&startup).is_ok_and(|t| t == script);
        if tick(ui, &mut boot, "Start with Windows and wait for Hearthstone") {
            let done = if boot {
                use std::io::Write;
                fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&startup)
                    .and_then(|mut file| file.write_all(script.as_bytes()))
            } else if fs::read_to_string(&startup).is_ok_and(|t| t == script) {
                fs::remove_file(startup)
            } else {
                Ok(())
            };
            if let Err(e) = done {
                self.status = e.to_string()
            }
        }
    }
    fn cards_section(&mut self, ui: &mut Panel) {
        heading(ui, "Cards and builds");
        let x = Checked::read(&self.root);
        let last = x.day.as_deref().map(day);
        if let Some(why) = &x.failed {
            let from = last.map_or(String::new(), |d| format!(" from {d}"));
            let text = format!("The last update did not work. MechaBob uses the cards{from}.");
            light(ui, ROSE, &text).on_hover_text(why);
        } else if x.fresh() {
            light(ui, AQUA, "Up to date");
        } else if let Some(d) = last {
            light(ui, HONEY, &format!("Last checked on {d}"));
        } else {
            light(ui, HONEY, "Not checked yet");
        }
        if x.day.is_some() {
            let patch = &self.cat.sample_patch;
            let patch = patch.split('.').take(3).collect::<Vec<_>>().join(".");
            let known = if patch.is_empty() {
                String::new()
            } else {
                format!("Builds and statistics are from patch {patch}. ")
            };
            ui.small(known + &x.news());
        }
        // Another program may have written the file, so ask the file itself.
        if cards_stamp(&self.root) != self.cards_stamp {
            ui.colored_label(HONEY, "Restart MechaBob to use the new cards.");
        }
        let busy = self.task.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new("Refresh cards and builds"))
            .clicked()
        {
            self.job("refresh")
        }
    }
    fn games_section(&mut self, ui: &mut Panel) {
        heading(ui, "Your games");
        ui.label("Everything about your matches stays on this computer.");
        let mut on = copies::on(&self.root);
        if tick(ui, &mut on, "Keep a copy of each game for rehearsals") {
            if let Err(e) = copies::turn(&self.root, on) {
                self.status = e.to_string();
            }
            self.copies = None;
        }
        if (self.copies).is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(5)) {
            self.copies = Some((Instant::now(), copies::amount(&self.root)));
        }
        let kept = self.copies.unwrap_or((Instant::now(), (0, 0))).1;
        ui.small(match (on, kept.0) {
            (true, 0) => "Hearthstone deletes its own logs after a few sessions. A copy is made two minutes after a log is finished. It holds player names, as the log does.".into(),
            (true, _) => format!(
                "{}. Hearthstone deletes its own logs after a few sessions. MechaBob keeps the last {} games, with the names of the other players as in the log.",
                stock(kept),
                copies::MOST
            ),
            (false, 0) => "Only games that Hearthstone still has a log of can be rehearsed.".into(),
            (false, _) => format!("{} are left from before.", stock(kept)),
        });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            let busy = self.task.is_some();
            if ui
                .add_enabled(!busy, egui::Button::new("Import earlier games"))
                .on_hover_text("Reads every log that Hearthstone still has")
                .clicked()
            {
                self.job("import")
            }
            if ui
                .button("Reload matches")
                .on_hover_text("Reads the saved matches again")
                .clicked()
            {
                self.status = self
                    .reload()
                    .err()
                    .map_or("Matches reloaded".into(), |e| e.to_string())
            }
            if !on && kept.0 > 0 && ui.button("Delete the copies").clicked() {
                self.status = match copies::clear(&self.root) {
                    Ok(()) => "Copies deleted. Your matches and replays are still here.".into(),
                    Err(e) => e.to_string(),
                };
                self.copies = None;
                self.kept = None;
            }
        });
    }
    fn habits(&mut self, ui: &mut Panel) {
        heading(ui, "After a paid refresh");
        ui.small(
            "How often you bought something next, before upgrading, freezing or refreshing again.",
        );
        let mut any = false;
        for (mode, groups) in ["Duos", "Solo"]
            .into_iter()
            .zip(self.profile.habits.samples)
        {
            for (label, (buys, n)) in [
                "most refreshes",
                "refreshes that left too little Gold for a minion",
            ]
            .into_iter()
            .zip(groups)
            {
                if n > 0 {
                    any = true;
                    let share = (100. * buys as f64 / n as f64).round();
                    rich(
                        ui,
                        format!("{mode}, {label}: {share}% ({buys} of {n} times)"),
                    );
                }
            }
        }
        if !any {
            tag(ui, "Nothing recorded yet.");
        }
    }
    fn win_model(&mut self, ui: &mut Panel) {
        heading(ui, "What your own fights teach MechaBob");
        ui.small("It learns on this computer which boards win for you, and may settle close calls with it. Each game is tested with earlier games only.");
        let hide_solo = self.hide_solo();
        for (mode, m) in ["Duos", "Solo"]
            .into_iter()
            .zip(&self.profile.models)
            .filter(|(mode, _)| !hide_solo || *mode == "Duos")
        {
            let (color, text) = if m.tested < 60 {
                (
                    MUTED,
                    format!("{mode}: still collecting, {} of 60 rounds tested", m.tested),
                )
            } else if m.error >= m.baseline {
                (
                    MUTED,
                    format!("{mode}: not in use, it did not beat your average"),
                )
            } else {
                (
                    AQUA,
                    format!("{mode}: in use, moves a close call by 0.45 points at most"),
                )
            };
            light(ui, color, &text);
            if m.tested > 0 {
                ui.small(format!(
                    "Learned from {} rounds and tested on {}. Its error is {:.3}, always guessing your average gives {:.3}. Lower is better.",
                    m.n, m.tested, m.error, m.baseline
                ));
            }
        }
    }
    /// For questions about a patch, and for anyone who helps with a problem.
    fn details(&mut self, ui: &mut Panel) {
        ui.small(format!("Data folder: {}", self.root.display()));
        if self.hide_solo() {
            // Solo shop samples never affect Duos advice.
        } else if self.cat.turns.fresh() {
            ui.small(format!(
                "Firestone Solo turns 1 to 10: {} cards, {}",
                self.cat.turns.cards.len(),
                self.cat.turns.date.get(..10).unwrap_or_default()
            ));
        } else {
            ui.small("Firestone Solo turns: unavailable or too old. The shop is scored with MechaBob's own rules.");
        }
        if let Ok(diff) = fs::read(self.root.join("pool-changes.json"))
            && let Ok(v) = serde_json::from_slice::<Value>(&diff)
        {
            for (key, label) in [
                ("added", "Added cards"),
                ("removed", "Removed cards"),
                ("mechanics", "New mechanics"),
                ("staleGuides", "Guides with missing core cards"),
            ] {
                let items = mechabob::model::list(&v[key])
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>();
                let items = if items.is_empty() {
                    "None".into()
                } else {
                    items.join(", ")
                };
                styled(ui, format!("{label}: {items}"), 14.5, MUTED);
            }
        }
        if let Ok(info) = fs::read_to_string(self.root.join("update-report.txt")) {
            styled(ui, info, 14.5, MUTED);
        }
    }
}
