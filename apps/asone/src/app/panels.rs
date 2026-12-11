//! Strefy okna: górny pasek eksportu, pasek narzędzi, raport eksportu, okna dialogowe, nakładki.

use std::time::Duration;

use egui::{Align2, Color32, CornerRadius, RichText, Ui, vec2};

use super::{AboutTab, AsOneApp, ReportEntry};

/// Statystyki z `git log` (generuje `build.rs`).
mod git_stats {
    pub struct ModelStat {
        pub company: &'static str,
        pub model: &'static str,
        pub commits: u32,
        pub added: u64,
        pub removed: u64,
        pub first: &'static str,
        pub last: &'static str,
    }
    include!(concat!(env!("OUT_DIR"), "/git_stats.rs"));
}

/// Współtwórcy w „O programie”: (login GitHub, imię, rola / wkład).
/// Dopisujemy tylko osoby z realnym wkładem – np. przyjętym pull requestem – nigdy „na zapas”.
fn contributors() -> [(&'static str, &'static str, &'static str); 1] {
    [("LucasTerg", "Lucas", t!("Twórca i główny deweloper"))]
}

/// Tekst w jednej linii (bez łamania) – kolumna i okno poszerzają się do jego długości.
fn one_line(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend));
}

/// 12345 → „12 345”.
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}
use crate::canvas::Tool;
use crate::document::DocId;
use crate::platform;
use crate::theme;

impl AsOneApp {
    pub(super) fn top_bar(&mut self, ui: &mut Ui, open: &[DocId]) {
        let pal = theme::p();
        let frame =
            egui::Frame::new().fill(pal.chrome).inner_margin(egui::Margin::symmetric(10, 6)).stroke(egui::Stroke::new(1.0, pal.separator));
        egui::Panel::top("top_bar").frame(frame).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(t!("Wklej nazwę:"));
                let field =
                    ui.add(egui::TextEdit::singleline(&mut self.base_name).hint_text(t!("np.: Nazwa-MARKA-Model")).desired_width(210.0));
                if field.changed() {
                    self.bump_name_epoch();
                }
                // Desktop: opcjonalne auto-wklejanie ze schowka przy wejściu kursora na pole.
                let hovered = field.hovered();
                let window_focused = ui.input(|i| i.focused);
                let entered = hovered && !self.name_field_hovered;
                let refocused_over_field = hovered && window_focused && !self.window_was_focused;
                self.name_field_hovered = hovered;
                self.window_was_focused = window_focused;
                if platform::CAN_HOVER_PASTE
                    && self.settings.auto_paste_on_hover
                    && !self.auto_paste_paused_session
                    && !ui.input(|i| i.pointer.any_down())
                    && !self.prefs.open
                    && self.dialogs.paste_confirm.is_none()
                    && (entered || refocused_over_field)
                {
                    self.pickers.paste_text_hover();
                }
                // Android: klawiatura systemowa w oknie edycji (GameActivity nie podaje tekstu do egui).
                #[cfg(target_os = "android")]
                if field.gained_focus() {
                    self.text_target = platform::TextTarget::Name;
                    crate::android::edit_text(t!("Wklej nazwę"), &self.base_name, false);
                    ui.memory_mut(|m| m.surrender_focus(field.id));
                }
                field.context_menu(|ui| {
                    if platform::CAN_PASTE && ui.button(t!("Wklej")).clicked() {
                        self.pickers.paste_text();
                        ui.close();
                    }
                    if ui.button(t!("Kopiuj")).clicked() {
                        ui.ctx().copy_text(self.base_name.clone());
                        ui.close();
                    }
                    if ui.button(t!("Wytnij")).clicked() {
                        ui.ctx().copy_text(std::mem::take(&mut self.base_name));
                        self.bump_name_epoch();
                        self.hover_ignored_clip = None;
                        ui.close();
                    }
                    if ui.button(t!("Wyczyść")).clicked() {
                        self.base_name.clear();
                        self.bump_name_epoch();
                        self.hover_ignored_clip = None;
                        ui.close();
                    }
                });
                if platform::CAN_PASTE && ui.button(t!("Wklej")).on_hover_text(t!("Wkleja nazwę ze schowka (zastępuje obecną)")).clicked()
                {
                    self.pickers.paste_text();
                }
                if platform::CAN_HOVER_PASTE
                    && self.settings.auto_paste_on_hover
                    && self.auto_paste_paused_session
                    && ui
                        .small_button("⏸")
                        .on_hover_text(t!("Automatyczne wklejanie ze schowka wstrzymane w tej sesji – kliknij, aby wznowić"))
                        .clicked()
                {
                    self.auto_paste_paused_session = false;
                    self.hover_ignored_clip = None;
                }
                if !self.base_name.is_empty() && ui.small_button("×").on_hover_text(t!("Wyczyść")).clicked() {
                    self.base_name.clear();
                    self.bump_name_epoch();
                    self.hover_ignored_clip = None;
                }
                ui.label(t!("Start nr:"));
                ui.add(egui::DragValue::new(&mut self.settings.start_number).range(1..=99_999))
                    .on_hover_text(t!("Numer pierwszego zdjęcia w paczce"));
                let first = self.settings.start_number.max(1) as usize;
                let preview = if self.settings.has_effective_name(&self.base_name) {
                    let naming = self.naming_options();
                    format!("» {}", self.settings.output_file_name(&self.base_name, first, None, &naming))
                } else {
                    "» …".to_string()
                };
                ui.colored_label(pal.text_dim, preview);
                ui.separator();

                if !self.settings.hide_export_format {
                    let current = self.settings.export_format;
                    egui::ComboBox::from_id_salt("export_format")
                        .width(64.0)
                        .selected_text(current.to_core().label())
                        .show_ui(ui, |ui| {
                            for f in crate::settings::ExportFormat::ALL {
                                ui.selectable_value(&mut self.settings.export_format, f, f.label());
                            }
                        })
                        .response
                        .on_hover_text(t!(
                            "Format zapisywanych plików. PNG i WebP zachowują przezroczystość (usunięte tło bez „Białe tło”)."
                        ));
                }
                let jpeg = !self.settings.export_format.to_core().has_alpha();
                ui.add_enabled(jpeg, egui::Label::new(t!("Jakość")));
                ui.add_enabled(jpeg, egui::Slider::new(&mut self.settings.quality, 1..=100).suffix(" %"))
                    .on_disabled_hover_text(t!("PNG i WebP zapisują się bezstratnie – jakość dotyczy tylko JPG."));
                ui.checkbox(&mut self.settings.limit_long_side, t!("Max dłuższy bok"));
                ui.add_enabled(
                    self.settings.limit_long_side,
                    egui::DragValue::new(&mut self.settings.max_long_side).range(16..=16384).suffix(" px"),
                );

                // Folder + „Zmień tylko nazwę” + „Zapisz z zakładek” to jedna grupa przy prawej krawędzi;
                // gdy nie mieści się w bieżącym wierszu, cała przechodzi do następnego (zamiast nachodzić).
                let group_id = ui.id().with("top_actions_width");
                let need = ui.ctx().data(|d| d.get_temp::<f32>(group_id)).unwrap_or(460.0);
                // W układzie zawijanym available_width() to cały wiersz – liczy się reszta bieżącego wiersza.
                if ui.available_rect_before_wrap().width() < need + 12.0 {
                    ui.end_row();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(job) = &self.export {
                        let done = job.entries.len();
                        ui.add(egui::ProgressBar::new(done as f32 / job.total.max(1) as f32).desired_width(170.0).text(t!(
                            "Zapisywanie {done}/{total}",
                            done = done,
                            total = job.total
                        )));
                    } else {
                        let blocker = self.export_blocker(open);
                        let button =
                            egui::Button::new(RichText::new(t!("Zapisz z zakładek ({n})", n = open.len())).strong().color(pal.on_accent))
                                .fill(pal.accent)
                                .min_size(vec2(170.0, 26.0));
                        let response = ui.add_enabled(blocker.is_none(), button);
                        let limits = self.settings.limits();
                        let limit_info = match (limits.max_width, limits.max_bytes) {
                            (Some(w), Some(b)) => t!(
                                "\nLimity: {w}×{h} px, {mb} MB (Ustawienia › Preferencje › Eksport)",
                                w = w,
                                h = limits.max_height.unwrap_or(w),
                                mb = format!("{:.1}", b as f64 / 1_048_576.0)
                            ),
                            _ => String::new(),
                        };
                        let response = match blocker {
                            Some(reason) => response.on_disabled_hover_text(reason),
                            None => response.on_hover_text(format!(
                                "{}{limit_info}",
                                t!(
                                    "Eksport {n} zdjęć w kolejności zakładek ({encoder}, Progressive JPEG, bez metadanych) · Ctrl+S",
                                    n = open.len(),
                                    encoder = asone_core::jpeg::ENCODER_NAME
                                )
                            )),
                        };
                        if response.clicked() {
                            let ctx = ui.ctx().clone();
                            self.start_export(&ctx, open);
                        }
                        if platform::FILE_OPS {
                            let blocker = self.rename_blocker(open);
                            let response =
                                ui.add_enabled(blocker.is_none(), egui::Button::new(t!("Zmień tylko nazwę")).min_size(vec2(0.0, 26.0)));
                            let response = match blocker {
                                Some(reason) => response.on_disabled_hover_text(reason),
                                None => response.on_hover_text(t!(
                                    "Zmienia nazwy {n} plików na dysku (w ich folderach) według wklejonej nazwy i kolejności zakładek – \
                                     bez zapisu nowych JPG. Najpierw pokaże listę zmian.",
                                    n = open.len()
                                )),
                            };
                            if response.clicked() {
                                self.prepare_rename(open);
                            }
                        }
                    }
                    if platform::CAN_PICK_FOLDER {
                        // Ikonka obok „Folder:” – powrót do domyślnego podfolderu obok zdjęć.
                        let sub = self.settings.out_subfolder_name();
                        let image = egui::Image::new(egui::include_image!("../../assets/icons/folder-default.svg"))
                            .fit_to_exact_size(vec2(16.0, 16.0))
                            .tint(pal.icon);
                        let reset = egui::Button::image(image).min_size(vec2(26.0, 26.0));
                        let custom = self.out_dir.is_some();
                        let response = ui.add_enabled(custom, reset);
                        let response = if custom {
                            response.on_hover_text(t!("Przywróć domyślny folder: „{sub}” obok zdjęć", sub = sub))
                        } else {
                            response.on_disabled_hover_text(t!(
                                "Zapis do domyślnego folderu „{sub}” obok zdjęć (nazwa: Ustawienia › Preferencje › Eksport)",
                                sub = sub
                            ))
                        };
                        if response.clicked() {
                            self.out_dir = None;
                        }
                        let dir = self.default_out_dir(open);
                        let label = dir
                            .as_ref()
                            .and_then(|d| d.file_name())
                            .map(|n| format!("Folder: {}", n.to_string_lossy()))
                            .unwrap_or_else(|| t!("Folder: …").into());
                        let hover = dir
                            .as_ref()
                            .map(|d| t!("Zapis do: {dir}\nKliknij, aby zmienić", dir = d.display()))
                            .unwrap_or_else(|| t!("Domyślnie podfolder obok zdjęć").into());
                        if ui.button(label).on_hover_text(hover).clicked() {
                            self.pickers.pick_output_folder(dir);
                        }
                    } else if cfg!(target_os = "android") {
                        ui.colored_label(pal.text_dim, t!("Zapis: Galeria › Pictures/AsOne"));
                    } else if platform::EXPORT_TO_FOLDER {
                        let dir = self.out_dir.clone().unwrap_or_default();
                        ui.colored_label(pal.text_dim, t!("Zapis: {dir}", dir = dir.display()));
                    } else {
                        ui.colored_label(pal.text_dim, t!("Zapis: pobierane pliki"));
                    }
                    let width = ui.min_rect().width();
                    ui.ctx().data_mut(|d| d.insert_temp(group_id, width));
                });
            });
        });
    }

    pub(super) fn tool_bar(&mut self, ui: &mut Ui) {
        let pal = theme::p();
        let frame = egui::Frame::new().fill(pal.chrome).inner_margin(egui::Margin::symmetric(5, 8));
        egui::Panel::left("tool_bar").exact_size(46.0).resizable(false).frame(frame).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                for tool in Tool::ALL {
                    let icon = match tool {
                        Tool::Move => egui::include_image!("../../assets/icons/move.svg"),
                        Tool::Crop => egui::include_image!("../../assets/icons/crop.svg"),
                        Tool::Eraser => egui::include_image!("../../assets/icons/eraser.svg"),
                        Tool::RectCut => egui::include_image!("../../assets/icons/marquee.svg"),
                    };
                    let selected = self.tool == tool;
                    let image =
                        egui::Image::new(icon).fit_to_exact_size(vec2(20.0, 20.0)).tint(if selected { pal.on_accent } else { pal.icon });
                    let button = egui::Button::image(image)
                        .selected(selected)
                        .min_size(vec2(34.0, 34.0))
                        .corner_radius(CornerRadius::same(pal.radius));
                    let hint = format!("{} ({})", tool.label(), tool.key().name());
                    if ui.add(button).on_hover_text(hint).clicked() {
                        self.tool = tool;
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
                let history = self.active_doc.and_then(|id| self.docs.get(&id)).map(|d| &d.history);
                let (can_undo, can_redo) = (history.is_some_and(|h| h.can_undo()), history.is_some_and(|h| h.can_redo()));
                for (redo, icon, enabled, hint) in [
                    (false, egui::include_image!("../../assets/icons/undo.svg"), can_undo, t!("Cofnij (Ctrl+Z)")),
                    (true, egui::include_image!("../../assets/icons/redo.svg"), can_redo, t!("Ponów (Ctrl+Shift+Z)")),
                ] {
                    let image = egui::Image::new(icon).fit_to_exact_size(vec2(20.0, 20.0)).tint(pal.icon);
                    let button = egui::Button::image(image).min_size(vec2(34.0, 34.0)).corner_radius(CornerRadius::same(pal.radius));
                    if ui.add_enabled(enabled, button).on_hover_text(hint).clicked()
                        && let Some(doc) = self.active_doc.and_then(|id| self.docs.get_mut(&id))
                    {
                        doc.step_history(redo);
                    }
                }
            });
        });
    }

    pub(super) fn report_window(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.report else { return };
        let pal = theme::p();
        let mut open = true;
        let (mut close, mut zip) = (false, false);
        egui::Window::new(t!("Eksport zakończony"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .movable(true)
            .default_pos(ctx.content_rect().center() - vec2(260.0, 200.0))
            .default_width(520.0)
            .show(ctx, |ui| {
                let saved = report.entries.iter().filter(|e| matches!(e, ReportEntry::Saved { .. })).count();
                let total_bytes: u64 =
                    report.entries.iter().map(|e| if let ReportEntry::Saved { bytes, .. } = e { *bytes } else { 0 }).sum();
                ui.label(t!(
                    "Zapisano {saved} z {total} plików · {kb} KB · {s} s",
                    saved = saved,
                    total = report.entries.len(),
                    kb = format!("{:.0}", total_bytes as f64 / 1024.0),
                    s = format!("{:.1}", report.elapsed.as_secs_f64())
                ));
                if let Some(dir) = &report.out_dir {
                    ui.colored_label(pal.text_dim, dir.display().to_string());
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    egui::Grid::new("report").num_columns(3).striped(true).show(ui, |ui| {
                        for e in &report.entries {
                            match e {
                                ReportEntry::Saved { name, bytes, size, quality, format, notes } => {
                                    ui.colored_label(pal.ok(), "✔");
                                    ui.vertical(|ui| {
                                        one_line(ui, RichText::new(name));
                                        for n in notes {
                                            one_line(ui, RichText::new(format!("↳ {}", crate::i18n::tr_core(n))).color(pal.warning));
                                        }
                                    });
                                    let kb = format!("{:.0}", *bytes as f64 / 1024.0);
                                    let info = if format.has_alpha() {
                                        t!(
                                            "{w}×{h} · {kb} KB · {format} bezstratnie",
                                            w = size[0],
                                            h = size[1],
                                            kb = kb,
                                            format = format.label()
                                        )
                                    } else {
                                        t!("{w}×{h} · {kb} KB · jakość {quality}", w = size[0], h = size[1], kb = kb, quality = quality)
                                    };
                                    one_line(ui, RichText::new(info));
                                }
                                ReportEntry::Failed { name, error } => {
                                    ui.colored_label(pal.danger, "✖");
                                    one_line(ui, RichText::new(name));
                                    one_line(ui, RichText::new(crate::i18n::tr_core(error)).color(pal.danger));
                                }
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if let Some(dir) = report.out_dir.as_ref().filter(|_| platform::CAN_PICK_FOLDER) {
                        if ui.button(t!("Otwórz folder")).clicked() {
                            platform::open_in_file_manager(dir);
                        }
                        if saved > 0 && ui.button(t!("Spakuj do ZIP…")).clicked() {
                            zip = true;
                        }
                    }
                    if ui.button(t!("Zamknij")).clicked() {
                        close = true;
                    }
                });
            });
        if zip {
            self.zip_last_export();
        }
        if !open || close {
            self.report = None;
        }
    }

    pub(super) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        let pal = theme::p();
        if let Some(mut dlg) = self.dialogs.paste_confirm.take() {
            let mut open = true;
            let mut accept = false;
            let mut reject = false;
            let naming = self.naming_options();
            let first = self.settings.start_number.max(1) as usize;
            let preview_new = self.settings.output_file_name(&dlg.proposed, first, None, &naming);
            egui::Window::new(t!("Nowa nazwa ze schowka"))
                .id(egui::Id::new("asone_paste_confirm"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .movable(true)
                .default_width(440.0)
                .default_pos(ctx.content_rect().center() - vec2(220.0, 120.0))
                .show(ctx, |ui| {
                    ui.label(t!("W polu jest już wpisana nazwa. Wprowadzić nową nazwę ze schowka?"));
                    ui.add_space(6.0);
                    egui::Grid::new("paste_confirm_grid").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                        ui.colored_label(pal.text_dim, t!("Obecna:"));
                        ui.label(&self.base_name);
                        ui.end_row();
                        ui.colored_label(pal.text_dim, t!("Nowa:"));
                        let edit = ui.add(egui::TextEdit::singleline(&mut dlg.proposed).desired_width(320.0));
                        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            accept = true;
                        }
                        ui.end_row();
                        ui.colored_label(pal.text_dim, t!("Plik #1:"));
                        ui.colored_label(pal.accent, RichText::new(&preview_new).monospace());
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    ui.checkbox(&mut dlg.pause_session, t!("Nie wklejaj już nazwy automatycznie w tej sesji"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let can_accept = !dlg.proposed.trim().is_empty();
                        let ok = egui::Button::new(RichText::new(t!("Wprowadź nową nazwę")).color(pal.on_accent)).fill(pal.accent);
                        if ui.add_enabled(can_accept, ok).clicked() {
                            accept = true;
                        }
                        if ui.button(t!("Zostaw obecną")).clicked() {
                            reject = true;
                        }
                    });
                });
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                reject = true;
            }
            if accept && !dlg.proposed.trim().is_empty() {
                if dlg.pause_session {
                    self.auto_paste_paused_session = true;
                }
                self.base_name = dlg.proposed.trim().to_string();
                self.bump_name_epoch();
                self.hover_ignored_clip = None;
            } else if reject || !open {
                if dlg.pause_session {
                    self.auto_paste_paused_session = true;
                }
                self.hover_ignored_clip = Some(dlg.source_clip);
            } else {
                self.dialogs.paste_confirm = Some(dlg);
            }
        }

        if let Some(ids) = self.dialogs.delete.clone() {
            let mut open = true;
            let mut choice = None;
            egui::Window::new(t!("Usuń z dysku"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .default_pos(ctx.content_rect().center() - vec2(220.0, 150.0))
                .show(ctx, |ui| {
                    ui.colored_label(pal.danger, RichText::new(t!("Ostrzeżenie")).strong());
                    ui.label(t!("Pliki ({n}) zostaną usunięte z dysku i z listy:", n = ids.len()));
                    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for id in &ids {
                            if let Some(p) = self.docs.get(id).and_then(|d| d.source.path()) {
                                ui.monospace(p.display().to_string());
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(t!("Przenieś do kosza")).clicked() {
                            choice = Some(true);
                        }
                        let danger =
                            egui::Button::new(RichText::new(t!("Usuń trwale (nieodwracalne)")).color(Color32::WHITE)).fill(pal.danger);
                        if ui.add(danger).clicked() {
                            choice = Some(false);
                        }
                        if ui.button(t!("Anuluj")).clicked() {
                            self.dialogs.delete = None;
                        }
                    });
                });
            if let Some(trash) = choice {
                self.dialogs.delete = None;
                self.delete_from_disk(&ids, trash);
            }
            if !open {
                self.dialogs.delete = None;
            }
        }

        if let Some(plans) = self.dialogs.rename.clone() {
            let mut open = true;
            let mut confirm = false;
            let changes = plans.iter().filter(|(_, p)| !p.is_noop()).count();
            egui::Window::new(t!("Zmień tylko nazwę"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_width(560.0)
                .default_pos(ctx.content_rect().center() - vec2(280.0, 180.0))
                .show(ctx, |ui| {
                    ui.label(t!(
                        "Pliki na dysku dostaną nowe nazwy ({changes} z {total}). Zawartość i folder się nie zmieniają.",
                        changes = changes,
                        total = plans.len()
                    ));
                    ui.colored_label(pal.text_dim, t!("Istniejące pliki o tych nazwach nie zostaną nadpisane."));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        egui::Grid::new("rename_preview").num_columns(3).striped(true).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
                            for (_, p) in &plans {
                                let name =
                                    |path: &std::path::Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                ui.monospace(name(&p.from));
                                ui.label("»");
                                if p.is_noop() {
                                    ui.colored_label(pal.text_dim, t!("bez zmian"));
                                } else {
                                    ui.colored_label(pal.accent, RichText::new(name(&p.to)).monospace());
                                }
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let ok = egui::Button::new(RichText::new(t!("Zmień nazwy ({changes})", changes = changes)).color(pal.on_accent))
                            .fill(pal.accent);
                        if ui.add_enabled(changes > 0, ok).clicked() {
                            confirm = true;
                        }
                        if ui.button(t!("Anuluj")).clicked() {
                            self.dialogs.rename = None;
                        }
                    });
                });
            if confirm {
                self.dialogs.rename = None;
                self.apply_rename(plans);
            }
            if !open {
                self.dialogs.rename = None;
            }
        }

        if self.dialogs.clear_list {
            let mut open = true;
            let mut confirm = false;
            let n = self.order.len();
            egui::Window::new(t!("Wyczyść listę"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .default_pos(ctx.content_rect().center() - vec2(200.0, 120.0))
                .show(ctx, |ui| {
                    ui.label(t!("Usunąć z listy wszystkie zdjęcia ({n})?", n = n));
                    ui.colored_label(pal.text_dim, t!("Pliki na dysku zostają; tracisz tylko ustawienia kadru, marginesów i maski."));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(t!("Wyczyść listę")).clicked() {
                            confirm = true;
                        }
                        if ui.button(t!("Anuluj")).clicked() {
                            self.dialogs.clear_list = false;
                        }
                    });
                });
            if confirm {
                self.dialogs.clear_list = false;
                self.clear_list();
            }
            if !open {
                self.dialogs.clear_list = false;
            }
        }

        if self.dialogs.shortcuts {
            let mut open = true;
            egui::Window::new(t!("Skróty klawiszowe"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .default_pos(ctx.content_rect().center() - vec2(280.0, 200.0))
                .show(ctx, |ui| {
                    egui::Grid::new("shortcuts").num_columns(2).striped(true).show(ui, |ui| {
                        for (k, v) in [
                            ("H / C / E / M", t!("Przesuwanie / Kadrowanie / Gumka / Wycinanie prostokątem")),
                            ("I", t!("Inspekcja tła")),
                            (t!("Kółko myszy"), t!("Zoom zdjęcia w punkt kursora")),
                            (t!("Spacja + LPM, środkowy"), t!("Przesuwanie widoku")),
                            ("Ctrl+0 / Ctrl+1", t!("Dopasuj zdjęcie / 100 %")),
                            ("Ctrl++ / Ctrl+−", t!("Skala interfejsu")),
                            (t!("[ ]  ·  Ctrl+kółko"), t!("Rozmiar pędzla (gumka)")),
                            (t!("LPM / PPM (Alt+LPM)"), t!("Gumka: usuń / przywróć")),
                            ("Delete / Shift+Delete / Esc", t!("Wytnij / przywróć zaznaczenie, odznacz")),
                            (t!("Enter, dwuklik"), t!("Zatwierdź kadr")),
                            (t!("Ctrl/Shift+klik"), t!("Zaznaczanie na liście plików")),
                            ("Ctrl+O / Ctrl+S / Ctrl+Q", t!("Dodaj zdjęcia / Zapisz z zakładek / Zakończ")),
                        ] {
                            ui.monospace(k);
                            ui.label(v);
                            ui.end_row();
                        }
                    });
                });
            self.dialogs.shortcuts = open;
        }

        if self.dialogs.about {
            let mut open = true;
            egui::Window::new(t!("O programie AsOne"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .movable(true)
                .default_size(vec2(660.0, 420.0))
                .min_size(vec2(540.0, 320.0))
                .default_pos(ctx.content_rect().center() - vec2(330.0, 210.0))
                .show(ctx, |ui| {
                    ui.vertical(|ui| {
                        // Pasek zakładek okna
                        ui.horizontal(|ui| {
                            for (tab, label) in [
                                (AboutTab::About, t!("O programie")),
                                (AboutTab::Contributors, t!("Współtwórcy")),
                                (AboutTab::Models, t!("Modele")),
                            ] {
                                if ui.add_sized(vec2(120.0, 26.0), egui::Button::selectable(self.dialogs.about_tab == tab, label)).clicked() {
                                    self.dialogs.about_tab = tab;
                                }
                            }
                        });
                        ui.separator();
                        ui.add_space(4.0);

                        match self.dialogs.about_tab {
                            AboutTab::About => {
                                ui.heading(format!("AsOne {}", env!("CARGO_PKG_VERSION")));
                                ui.add_space(4.0);
                                ui.label(t!("Zdjęcia produktowe do internetu: kadr, marginesy, białe tło, limity, usuwanie tła przez modele AI (BRIA RMBG) i Progressive JPEG bez metadanych."));
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(t!("Wersja:")).strong());
                                    ui.monospace(env!("CARGO_PKG_VERSION"));
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(t!("Kod źródłowy:")).strong());
                                    if ui.link("https://github.com/LucasTerg/AsOne").on_hover_text(t!("Otwórz repozytorium GitHub")).clicked() {
                                        crate::platform::open_url("https://github.com/LucasTerg/AsOne");
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(t!("Film:")).strong());
                                    if ui.link("asone.lmk.one/promo").on_hover_text(t!("Otwórz film w przeglądarce")).clicked() {
                                        crate::platform::open_url(&crate::platform::promo_url());
                                    }
                                });
                                ui.add_space(6.0);
                                ui.separator();
                                ui.add_space(4.0);
                                ui.label(RichText::new(t!("Komponenty systemowe:")).strong());
                                ui.colored_label(pal.text_dim, t!("• Kompresja: {encoder}", encoder = asone_core::jpeg::ENCODER_NAME));
                                ui.colored_label(pal.text_dim, t!("• Silnik AI: ONNX Runtime (ort) – RMBG 1.4 & 2.0 BiRefNet"));
                                if let Some(g) = &self.gpu {
                                    ui.colored_label(pal.text_dim, t!("• Akceleracja graficzna: wgpu (maks. tekstura GPU: {px} px)", px = g.max_texture_dim));
                                }
                            }
                            AboutTab::Contributors => {
                                ui.heading(t!("Współtwórcy"));
                                ui.add_space(4.0);
                                ui.colored_label(
                                    pal.text_dim,
                                    t!("Twórca projektu i osoby, które wniosły do AsOne realny wkład – np. przyjętym pull requestem:"),
                                );
                                ui.add_space(8.0);
                                egui::Grid::new("about_contributors").striped(true).num_columns(3).spacing(vec2(20.0, 10.0)).show(ui, |ui| {
                                    ui.label(RichText::new(t!("Użytkownik")).strong());
                                    ui.label(RichText::new(t!("Imię")).strong());
                                    ui.label(RichText::new(t!("Rola / Wkład")).strong());
                                    ui.end_row();
                                    for (login, name, role) in contributors() {
                                        let url = format!("https://github.com/{login}");
                                        if ui.link(format!("@{login}")).on_hover_text(format!("GitHub: {login}")).clicked() {
                                            crate::platform::open_url(&url);
                                        }
                                        ui.label(name);
                                        ui.label(role);
                                        ui.end_row();
                                    }
                                });
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.label(t!("Chcesz pomóc?"));
                                    if ui.link(t!("Pull requesty na GitHubie")).clicked() {
                                        crate::platform::open_url("https://github.com/LucasTerg/AsOne/pulls");
                                    }
                                });
                            }
                            AboutTab::Models => {
                                use git_stats::{MODEL_STATS, STATS_HEAD, TOTAL_COMMITS};
                                ui.heading(t!("Modele AI"));
                                ui.add_space(4.0);
                                ui.colored_label(pal.text_dim, t!("Udział modeli AI w kodzie – wyliczone z git log przy budowaniu programu:"));
                                ui.add_space(8.0);
                                if MODEL_STATS.is_empty() {
                                    ui.colored_label(pal.warning, t!("Brak danych (program zbudowany bez repozytorium git)."));
                                } else {
                                    egui::ScrollArea::horizontal().show(ui, |ui| {
                                        egui::Grid::new("about_models").striped(true).num_columns(6).spacing(vec2(16.0, 8.0)).show(ui, |ui| {
                                            for h in [t!("Firma"), t!("Model"), t!("Commity"), t!("% commitów"), t!("Wiersze +/−"), t!("Okres")] {
                                                ui.label(RichText::new(h).strong());
                                            }
                                            ui.end_row();
                                            for m in MODEL_STATS {
                                                ui.label(m.company);
                                                ui.label(m.model);
                                                ui.label(m.commits.to_string());
                                                ui.label(format!("{:.0} %", 100.0 * m.commits as f64 / TOTAL_COMMITS.max(1) as f64));
                                                ui.colored_label(pal.ok(), format!("+{} / −{}", group(m.added), group(m.removed)));
                                                ui.label(if m.first == m.last { m.first.to_string() } else { format!("{} – {}", m.first, m.last) });
                                                ui.end_row();
                                            }
                                        });
                                    });
                                    ui.add_space(8.0);
                                    ui.small(t!(
                                        "Wszystkich commitów: {total} · ostatni: {head}. Model = stopka „Co-Authored-By” commita \
                                         lub wpis w ai-coauthors.txt; wiersze bez vendor/ i Cargo.lock.",
                                        total = TOTAL_COMMITS,
                                        head = STATS_HEAD
                                    ));
                                }
                            }
                        }
                    });
                });
            self.dialogs.about = open;
        }
    }

    pub(super) fn overlays(&mut self, ctx: &egui::Context) {
        let pal = theme::p();
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
            let rect = ctx.content_rect();
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(170));
            painter.rect_stroke(rect.shrink(12.0), CornerRadius::same(6), egui::Stroke::new(2.0, pal.accent), egui::StrokeKind::Inside);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                t!("Upuść, aby dodać do listy plików"),
                egui::FontId::proportional(22.0),
                Color32::WHITE,
            );
        }
        if let Some((text, error, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(5) {
                self.toast = None;
            } else {
                let color = if *error { pal.danger } else { pal.text };
                egui::Area::new(egui::Id::new("toast"))
                    .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -16.0))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).fill(pal.card).show(ui, |ui| {
                            // W jednej linii, dopóki mieści się w oknie; dłuższe – zawijane do szerokości okna.
                            let max_w = (ctx.content_rect().width() - 64.0).max(200.0);
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            let one_line = ui.painter().layout_no_wrap(text.clone(), font, color).size().x;
                            let wrap = if one_line <= max_w {
                                egui::TextWrapMode::Extend
                            } else {
                                ui.set_width(max_w);
                                egui::TextWrapMode::Wrap
                            };
                            ui.add(egui::Label::new(RichText::new(text.as_str()).color(color)).wrap_mode(wrap));
                        });
                    });
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }
}
