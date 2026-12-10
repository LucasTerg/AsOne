//! Pliki: dodawanie, zakładki, kolejność, operacje na plikach (ZIP, PDF, kosz, GIMP) i eksport.

use std::collections::HashSet;
use std::path::PathBuf;

use asone_core::archive::{PdfPage, images_to_pdf, zip_files};
use asone_core::autocrop::{DEFAULT_THRESHOLD, content_bbox};
use asone_core::imageio::fit_within;
use asone_core::naming::build_archive_stem;
use egui_dock::{Node, NodeIndex, NodePath, Split, SurfaceIndex};

use super::{AsOneApp, ExportJob, OpsMsg};
use crate::document::{DocId, Document, LoadState, ThumbState};
use crate::export::{ExportItem, ExportSettings};
use crate::platform::{self, ImageSource, SaveKind};
use crate::tabs::{Action, AppTab, RecentPreview, move_in_order, photo_tab_order, reorder_photo_tabs};

impl AsOneApp {
    pub(super) fn add_sources(&mut self, sources: Vec<ImageSource>, skipped: usize) {
        let mut known: HashSet<String> = self.docs.values().map(|d| d.source.key()).collect();
        let (mut added, mut dupes) = (0, 0);
        for source in sources {
            if !known.insert(source.key()) {
                dupes += 1;
                continue;
            }
            let id = DocId(self.next_id);
            self.next_id += 1;
            self.loader.request_thumbnail(id, source.clone());
            self.docs.insert(id, Document::new(id, source));
            self.order.push(id);
            added += 1;
        }
        // Foldery dodanych plików trafiają do „Ostatnich” na ekranie startowym.
        let mut dirs: Vec<String> = Vec::new();
        for id in &self.order[self.order.len() - added..] {
            if let Some(dir) = self.docs.get(id).and_then(|d| d.source.path()?.parent().map(|p| p.display().to_string()))
                && !dirs.contains(&dir)
            {
                dirs.push(dir);
            }
        }
        if !dirs.is_empty() {
            self.settings.remember_folders(&dirs);
            for dir in &dirs {
                self.recent_previews.remove(dir);
            }
        }
        let mut msg = t!("Dodano zdjęć: {n}", n = added);
        if dupes > 0 {
            msg.push_str(&t!(" · pominięto duplikaty: {n}", n = dupes));
        }
        if skipped > 0 {
            msg.push_str(&t!(" · nieobsługiwane pliki: {n}", n = skipped));
        }
        self.toast(msg, added == 0);
    }

    pub(super) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        // Przeglądarka: zawartość plików czyta się asynchronicznie, wynik przyjdzie kanałem.
        #[cfg(target_arch = "wasm32")]
        self.pickers.read_dropped(dropped);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let paths: Vec<PathBuf> = dropped.iter().map(|f| f.path().to_path_buf()).collect();
            let dropped_files = paths.iter().filter(|p| !p.is_dir()).count();
            let expanded = asone_core::imageio::expand_paths(paths.clone());
            let from_files = expanded.iter().filter(|p| paths.contains(p)).count();
            self.add_sources(
                expanded.into_iter().map(ImageSource::Path).collect(),
                dropped_files.saturating_sub(from_files),
            );
        }
    }

    fn load_folder(&mut self) {
        let dir = PathBuf::from(self.folder_input.trim());
        let files = asone_core::imageio::expand_paths([dir.clone()]);
        if files.is_empty() {
            self.toast(t!("Brak zdjęć w {dir} (lub brak uprawnień)", dir = dir.display()), true);
        } else {
            self.add_sources(files.into_iter().map(ImageSource::Path).collect(), 0);
        }
    }

    // --- Zakładki --------------------------------------------------------------------------

    pub(super) fn open_doc(&mut self, id: DocId) {
        let tab = AppTab::Photo(id);
        if let Some(path) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(NodePath { surface: path.surface, node: path.node });
        } else {
            let order = photo_tab_order(&self.dock);
            let last_photo = order.last().and_then(|l| self.dock.find_tab(&AppTab::Photo(*l)));
            if let Some(last) = last_photo {
                let node = NodePath { surface: last.surface, node: last.node };
                if let Ok(leaf) = self.dock.leaf_mut(node) {
                    leaf.append_tab(tab);
                }
                self.dock.set_focused_node_and_surface(node);
            } else if platform::COMPACT_LAYOUT
                && let Some(list) = self.dock.find_tab(&AppTab::FileList)
            {
                // Telefon: zdjęcie jako kolejna zakładka obok listy – na całą szerokość ekranu.
                let node = NodePath { surface: list.surface, node: list.node };
                if let Ok(leaf) = self.dock.leaf_mut(node) {
                    leaf.append_tab(tab);
                }
                self.dock.set_focused_node_and_surface(node);
            } else {
                // Pierwsze zdjęcie: cały dotychczasowy układ (Opcje listy + Lista plików) zostaje
                // po lewej, zdjęcia obok.
                let list = NodePath { surface: SurfaceIndex::main(), node: NodeIndex::root() };
                let [_, new] = self.dock.split(list, Split::Right, 0.28, Node::leaf(tab));
                self.dock.set_focused_node_and_surface(NodePath { surface: list.surface, node: new });
            }
            // Zakładka trafia na miejsce wynikające z kolejności listy.
            self.sync_order();
            if let Some(path) = self.dock.find_tab(&tab) {
                let _ = self.dock.set_active_tab(path);
            }
        }
        if let Some(doc) = self.docs.get_mut(&id)
            && matches!(doc.load, LoadState::NotLoaded | LoadState::Failed(_))
        {
            doc.load = LoadState::Loading;
            self.loader.request_full(id, doc.source.clone());
        }
        self.active_doc = Some(id);
    }

    fn close_tab(&mut self, id: DocId) {
        if let Some(path) = self.dock.find_tab(&AppTab::Photo(id)) {
            self.dock.remove_tab(path);
        }
    }

    pub(super) fn clear_list(&mut self) {
        let all = self.order.clone();
        let n = all.len();
        self.remove_docs(&all);
        self.toast(t!("Wyczyszczono listę ({n} zdjęć) – pliki na dysku zostały", n = n), false);
    }

    fn remove_docs(&mut self, ids: &[DocId]) {
        for id in ids {
            self.close_tab(*id);
            self.docs.remove(id);
            self.forget_metadata(*id);
            self.selected.remove(id);
            if self.active_doc == Some(*id) {
                self.active_doc = None;
            }
        }
        self.order.retain(|d| !ids.contains(d));
    }

    pub(super) fn reload(&mut self, ids: &[DocId]) {
        for id in ids {
            self.forget_metadata(*id);
            let Some(doc) = self.docs.get_mut(id) else { continue };
            // Po „Spłaszcz”: powrót do pliku – kadr i marginesy odnosiły się do spłaszczonego obrazu.
            if doc.content.take().is_some() {
                doc.edits = asone_core::edits::EditParams { bg_color: doc.edits.bg_color, ..Default::default() };
                doc.overlay_image = None;
                doc.overlay_texture = None;
            }
            doc.thumb = ThumbState::Loading;
            doc.file_size = doc.source.size_hint();
            self.loader.request_thumbnail(*id, doc.source.clone());
            if !matches!(doc.load, LoadState::NotLoaded) {
                doc.load = LoadState::Loading;
                self.loader.request_full(*id, doc.source.clone());
            }
        }
    }

    pub(super) fn apply_actions(&mut self, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::Open(id) => self.open_doc(id),
                Action::CloseTab(id) => self.close_tab(id),
                Action::Remove(ids) => self.remove_docs(&ids),
                Action::OpenAll => {
                    for id in self.order.clone() {
                        self.open_doc(id);
                    }
                }
                Action::AddFiles => self.pickers.pick_images(),
                Action::LoadFolder => self.load_folder(),
                Action::SwitchTool(t) => self.tool = t,
                Action::Move { id, target, before } => {
                    move_in_order(&mut self.order, id, target, before);
                    let open: HashSet<DocId> = photo_tab_order(&self.dock).into_iter().collect();
                    let desired: Vec<DocId> = self.order.iter().copied().filter(|d| open.contains(d)).collect();
                    reorder_photo_tabs(&mut self.dock, &desired);
                    self.last_tabs = photo_tab_order(&self.dock);
                }
                Action::OpenFile(id) => {
                    if let Some(p) = self.docs.get(&id).and_then(|d| d.source.path()) {
                        platform::open_path(p);
                    }
                }
                Action::OpenFolder(id) => {
                    if let Some(dir) = self.docs.get(&id).and_then(|d| d.source.path()?.parent()) {
                        platform::open_in_file_manager(dir);
                    }
                }
                Action::EditInGimp(id) => {
                    if let Some(p) = self.docs.get(&id).and_then(|d| d.source.path()).map(|p| p.to_path_buf()) {
                        match platform::open_in_gimp(&p) {
                            Ok(()) => self.toast(t!("Otwarto w GIMP – po zapisaniu użyj „Wczytaj ponownie z dysku”"), false),
                            Err(e) => self.toast(e, true),
                        }
                    }
                }
                Action::Reload(ids) => self.reload(&ids),
                Action::ZipSelected(ids) => {
                    self.pending_save = self.paths_of(&ids);
                    let name = self.archive_name("zip");
                    let start = self.pending_save.first().and_then(|p| p.parent()).map(|p| p.to_path_buf());
                    self.pickers.pick_save_target(SaveKind::ZipSelected, name, start);
                }
                Action::PdfSelected(ids) => {
                    self.pending_pdf = ids;
                    let name = self.archive_name("pdf");
                    let start = self.pending_pdf.first().and_then(|id| self.docs.get(id)?.source.path()?.parent().map(|p| p.to_path_buf()));
                    self.pickers.pick_save_target(SaveKind::PdfSelected, name, start);
                }
                Action::DeleteFromDisk(ids) => self.dialogs.delete = Some(ids),
                Action::CloseAllTabs => {
                    for id in photo_tab_order(&self.dock) {
                        self.close_tab(id);
                    }
                    self.selected.clear();
                }
                Action::ClearList => self.dialogs.clear_list = true,
                Action::SetVersion(ids, version) => {
                    for id in ids {
                        if let Some(doc) = self.docs.get_mut(&id) {
                            doc.version = version;
                        }
                    }
                }
                Action::Canvas(id, action) => self.canvas_action(id, action),
                Action::ScaleBrush(f) => self.brush.radius = (self.brush.radius * f).clamp(1.0, 1000.0),
                Action::AddFolder => self.pickers.pick_image_folder(),
                Action::OpenRecent(dir) => {
                    let path = PathBuf::from(&dir);
                    if path.is_dir() {
                        let files = asone_core::imageio::expand_paths([path]);
                        if files.is_empty() {
                            self.toast(t!("W folderze nie ma zdjęć: {dir}", dir = dir), true);
                        }
                        self.add_sources(files.into_iter().map(ImageSource::Path).collect(), 0);
                    } else {
                        self.toast(t!("Folder nie istnieje: {dir}", dir = dir), true);
                        self.recent_previews.insert(dir, RecentPreview::Missing);
                    }
                }
                Action::ForgetRecent(dir) => {
                    self.settings.recent_folders.retain(|d| *d != dir);
                    self.recent_previews.remove(&dir);
                }
            }
        }
    }

    fn paths_of(&self, ids: &[DocId]) -> Vec<PathBuf> {
        ids.iter().filter_map(|id| self.docs.get(id)?.source.path().map(|p| p.to_path_buf())).collect()
    }

    fn archive_name(&self, ext: &str) -> String {
        let stem = build_archive_stem(&self.base_name, "zdjecia", &self.naming_options());
        format!("{stem}.{ext}")
    }

    // --- ZIP / PDF / kosz ------------------------------------------------------------------

    /// Wybrano miejsce zapisu ZIP/PDF: praca idzie w tle.
    pub(super) fn save_archive(&mut self, kind: SaveKind, target: PathBuf) {
        let tx = self.ops_tx.clone();
        match kind {
            SaveKind::ZipSelected | SaveKind::ZipExport => {
                let files = std::mem::take(&mut self.pending_save);
                self.ops.spawn(move || {
                    let msg = match zip_files(&files, &target) {
                        Ok(n) => OpsMsg::Toast(t!("ZIP: {n} plików → {path}", n = n, path = target.display()), false),
                        Err(e) => OpsMsg::Toast(format!("ZIP: {e}"), true),
                    };
                    let _ = tx.send(msg);
                });
            }
            SaveKind::PdfSelected => {
                let max_dim = self.gpu.as_ref().map_or(8192, |g| g.max_texture_dim);
                let jobs: Vec<_> = std::mem::take(&mut self.pending_pdf)
                    .iter()
                    .filter_map(|id| {
                        let d = self.docs.get(id)?;
                        let mask = (d.edits.use_bg_removal && !d.mask_cpu.is_empty()).then(|| d.mask_cpu.clone());
                        Some((d.source.clone(), d.edits.clone(), mask))
                    })
                    .collect();
                self.ops.spawn(move || {
                    let pages: Result<Vec<PdfPage>, String> = jobs
                        .into_iter()
                        .map(|(source, edits, mask)| {
                            let (img, _) = crate::loader::decode_for_gpu(&source, max_dim)?;
                            let (size, rgb) = asone_core::compose::compose_rgb(&img, mask.as_deref(), &edits);
                            let (size, rgb) = asone_core::imageio::resize_rgb(size, rgb, fit_within(size, 2000))?;
                            let jpeg = asone_core::jpeg::encode_jpeg_baseline(&rgb, size, 85)?;
                            Ok(PdfPage { size, jpeg })
                        })
                        .collect();
                    let msg = match pages.and_then(|p| {
                        let n = p.len();
                        std::fs::write(&target, images_to_pdf(&p)).map(|()| n).map_err(|e| e.to_string())
                    }) {
                        Ok(n) => OpsMsg::Toast(t!("PDF: {n} stron → {path}", n = n, path = target.display()), false),
                        Err(e) => OpsMsg::Toast(format!("PDF: {e}"), true),
                    };
                    let _ = tx.send(msg);
                });
            }
        }
    }

    /// „Usuń z dysku”: `trash` – do kosza, inaczej trwale.
    pub(super) fn delete_from_disk(&mut self, ids: &[DocId], trash: bool) {
        let paths = self.paths_of(ids);
        let result = if trash {
            platform::move_to_trash(&paths)
        } else {
            paths.iter().try_for_each(|p| std::fs::remove_file(p).map_err(|e| format!("{}: {e}", p.display())))
        };
        match result {
            Ok(()) => {
                self.remove_docs(ids);
                let msg = if trash {
                    t!("Przeniesiono do kosza: {n}", n = paths.len())
                } else {
                    t!("Usunięto trwale: {n}", n = paths.len())
                };
                self.toast(msg, false);
            }
            Err(e) => self.toast(e, true),
        }
    }

    pub(super) fn auto_crop(&mut self, id: DocId) {
        let Some(doc) = self.docs.get(&id) else { return };
        let max_dim = self.gpu.as_ref().map_or(8192, |g| g.max_texture_dim);
        let source = doc.pixel_source();
        let mask = (doc.edits.use_bg_removal && doc.mask_cpu.iter().any(|&v| v < 255)).then(|| doc.mask_cpu.clone());
        let tx = self.ops_tx.clone();
        self.ops.spawn(move || {
            let rect = crate::loader::decode_for_gpu(&source, max_dim)
                .ok()
                .and_then(|(img, _)| content_bbox(&img, mask.as_deref(), DEFAULT_THRESHOLD));
            let _ = tx.send(OpsMsg::AutoCrop { id, rect });
        });
    }

    // --- Eksport ---------------------------------------------------------------------------

    pub(super) fn default_out_dir(&self, open: &[DocId]) -> Option<PathBuf> {
        if let Some(dir) = &self.out_dir {
            return Some(dir.clone());
        }
        let sub = self.settings.out_subfolder_name();
        open.iter()
            .chain(self.order.iter())
            .find_map(|id| self.docs.get(id)?.source.path()?.parent().map(|p| p.join(&sub)))
    }

    pub(super) fn export_blocker(&self, open: &[DocId]) -> Option<&'static str> {
        if self.export.is_some() {
            Some(t!("Trwa eksport"))
        } else if open.is_empty() {
            Some(t!("Otwórz zdjęcia w zakładkach (kliknij miniaturę)"))
        } else if !self.settings.has_effective_name(&self.base_name) {
            Some(t!("Wklej lub wpisz nazwę (lub włącz zapis bez nazwy w Preferencjach)"))
        } else if self.gpu.is_none() {
            Some(t!("Brak GPU (wgpu)"))
        } else if open.iter().any(|id| self.docs.get(id).is_none_or(|d| !d.is_ready())) {
            Some(t!("Poczekaj, aż wszystkie otwarte zdjęcia się wczytają"))
        } else if platform::EXPORT_TO_FOLDER && self.default_out_dir(open).is_none() {
            Some(t!("Wybierz folder docelowy"))
        } else {
            None
        }
    }

    /// Dlaczego „Zmień tylko nazwę” jest nieaktywne (`None` = można).
    pub(super) fn rename_blocker(&self, open: &[DocId]) -> Option<&'static str> {
        if !platform::FILE_OPS {
            Some(t!("Zmiana nazw plików działa w wersji desktopowej"))
        } else if self.export.is_some() {
            Some(t!("Trwa eksport"))
        } else if self.any_saving() {
            Some(t!("Trwa zapisywanie"))
        } else if open.is_empty() {
            Some(t!("Otwórz zdjęcia w zakładkach (kliknij miniaturę)"))
        } else if !self.settings.has_effective_name(&self.base_name) {
            Some(t!("Wklej lub wpisz nazwę (lub włącz zapis bez nazwy w Preferencjach)"))
        } else if open.iter().any(|id| self.docs.get(id).is_none_or(|d| d.source.path().is_none())) {
            Some(t!("Zdjęcia muszą być plikami na dysku"))
        } else {
            None
        }
    }

    /// „Zmień tylko nazwę”: przygotowuje podgląd (okno z potwierdzeniem).
    pub(super) fn prepare_rename(&mut self, open: &[DocId]) {
        if self.rename_blocker(open).is_some() {
            return;
        }
        let start = self.settings.start_number.max(1) as usize;
        let naming = self.naming_options();
        let files: Vec<(PathBuf, Option<u8>)> = open
            .iter()
            .filter_map(|id| self.docs.get(id).and_then(|d| Some((d.source.path()?.to_path_buf(), d.version))))
            .collect();
        let plans = asone_core::rename::plan_rename_with(&self.base_name, start, &files, &naming);
        self.dialogs.rename = Some(open.iter().copied().zip(plans).collect());
    }

    /// Wykonuje zatwierdzoną zmianę nazw i podmienia ścieżki w dokumentach.
    pub(super) fn apply_rename(&mut self, plans: Vec<(DocId, asone_core::rename::RenamePlan)>) {
        // „Zapisz” pisze pod ścieżką z chwili kliknięcia – zmiana nazwy w trakcie rozjechałaby plik i zakładkę.
        if self.any_saving() {
            self.toast(t!("Trwa zapisywanie – zmień nazwy, gdy się skończy"), true);
            return;
        }
        let only: Vec<_> = plans.iter().map(|(_, p)| p.clone()).collect();
        let results = asone_core::rename::rename_files(&only);
        let (mut changed, mut errors) = (0, Vec::new());
        for ((id, plan), result) in plans.into_iter().zip(results) {
            match result {
                Ok(path) => {
                    if !plan.is_noop() {
                        changed += 1;
                    }
                    self.forget_metadata(id);
                    if let Some(doc) = self.docs.get_mut(&id) {
                        doc.source = ImageSource::Path(path);
                        doc.file_name = doc.source.name();
                    }
                }
                Err(e) => errors.push(e),
            }
        }
        match errors.as_slice() {
            [] => self.toast(t!("Zmieniono nazwy plików: {n}", n = changed), false),
            [first, ..] => self.toast(t!("Zmieniono: {n} · błędy: {errors} – {first}", n = changed, errors = errors.len(), first = first), true),
        }
    }

    /// Czy zdjęcie jest właśnie zapisywane („Zapisz”) – wtedy jego edycja jest zablokowana.
    pub(super) fn is_saving(&self, id: DocId) -> bool {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        return self.saving.iter().any(|s| s.id == id);
        #[cfg(any(target_arch = "wasm32", target_os = "android"))]
        {
            let _ = id;
            false
        }
    }

    pub(super) fn any_saving(&self) -> bool {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        return !self.saving.is_empty();
        #[cfg(any(target_arch = "wasm32", target_os = "android"))]
        false
    }

    /// „Zapisz”: obraz wynikowy w miejsce otwartego pliku (desktop); po zapisie zdjęcie wczytuje się
    /// z dysku od nowa, bez kadru i marginesów (są już w pliku).
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub(super) fn save_in_place(&mut self, id: DocId) {
        let Some(gpu) = self.gpu.clone() else { return };
        let ctx = self.loader.ctx().clone();
        let quality = self.settings.quality.max(95);
        let Some(doc) = self.docs.get_mut(&id) else { return };
        let Some(path) = doc.source.path().map(|p| p.to_path_buf()) else { return };
        if !doc.is_ready() || doc.busy.is_some() || self.saving.iter().any(|s| s.id == id) {
            return;
        }
        if doc.downscaled_from.is_some() {
            self.toast(t!("Zdjęcie jest większe niż limit karty graficznej – zapis zmniejszyłby plik, więc go pomijam"), true);
            return;
        }
        let Some(g) = doc.gpu.as_ref() else { return };
        let item = ExportItem {
            file_name: doc.file_name.clone(),
            edits: doc.edits.clone(),
            overlay: doc.overlay_image.clone().filter(|_| doc.edits.overlay.is_some()),
            gpu: crate::renderer::OffscreenSource {
                source_view: g.source_view.clone(),
                mask_view: g.mask_view.clone(),
                size: g.size,
                mip_count: g.mip_count,
            },
        };
        doc.busy = Some(crate::document::Busy::new(t!("Zapisywanie…")));
        let rx = crate::export::save_in_place(gpu, item, path, quality, ctx);
        self.saving.push(super::SaveJob { id, rx });
    }

    /// Wyniki „Zapisz”: komunikat i ponowne wczytanie zapisanego pliku.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub(super) fn poll_saving(&mut self) {
        let mut done = Vec::new();
        self.saving.retain(|job| match job.rx.try_recv() {
            Ok(result) => {
                done.push((job.id, result));
                false
            }
            Err(crossbeam_channel::TryRecvError::Empty) => true,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                done.push((job.id, Err(t!("Zapis przerwany").to_string())));
                false
            }
        });
        for (id, result) in done {
            let Some(doc) = self.docs.get_mut(&id) else { continue };
            doc.busy = None;
            let name = doc.file_name.clone();
            match result {
                Ok(saved) => {
                    // Kadr, marginesy, tło i warstwa są już w pliku – zaczynamy od czystych ustawień.
                    doc.edits = asone_core::edits::EditParams { bg_color: doc.edits.bg_color, ..Default::default() };
                    doc.overlay_image = None;
                    doc.overlay_texture = None;
                    doc.content = None;
                    doc.selection = None;
                    doc.margins_linked = false;
                    doc.mask_touched = false;
                    doc.camera.needs_fit = true;
                    doc.reset_history();
                    self.reload(&[id]);
                    let kb = format!("{:.0}", saved.bytes as f64 / 1024.0);
                    let text = if saved.trashed {
                        t!("Zapisano {name} ({kb} KB) – poprzednia wersja jest w koszu", name = name, kb = kb)
                    } else {
                        t!("Zapisano {name} ({kb} KB)", name = name, kb = kb)
                    };
                    self.toast(text, false);
                }
                Err(e) => self.toast(t!("Nie zapisano {name}: {e}", name = name, e = crate::i18n::tr_core(&e)), true),
            }
        }
    }

    pub(super) fn start_export(&mut self, ctx: &egui::Context, open: &[DocId]) {
        if self.export_blocker(open).is_some() {
            return;
        }
        let Some(gpu) = self.gpu.clone() else { return };
        let start = self.settings.start_number.max(1) as usize;
        let naming = self.naming_options();
        let archive_stem = build_archive_stem(&self.base_name, "zdjecia", &naming);
        let format = self.settings.export_format.to_core();
        let items: Vec<ExportItem> = open
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let doc = self.docs.get(id)?;
                let g = doc.gpu.as_ref()?;
                #[cfg(target_arch = "wasm32")]
                let _ = g;
                Some(ExportItem {
                    file_name: self.settings.output_file_name(&self.base_name, start + i, doc.version, &naming),
                    edits: doc.edits.clone(),
                    overlay: doc.overlay_image.clone().filter(|_| doc.edits.overlay.is_some()),
                    #[cfg(not(target_arch = "wasm32"))]
                    gpu: crate::renderer::OffscreenSource {
                        source_view: g.source_view.clone(),
                        mask_view: g.mask_view.clone(),
                        size: g.size,
                        mip_count: g.mip_count,
                    },
                    #[cfg(target_arch = "wasm32")]
                    source: doc.pixel_source(),
                    #[cfg(target_arch = "wasm32")]
                    mask: doc.mask_cpu.clone(),
                    #[cfg(target_arch = "wasm32")]
                    max_texture_dim: gpu.max_texture_dim,
                })
            })
            .collect();
        let out_dir = self.default_out_dir(open);
        let settings = ExportSettings {
            format,
            quality: self.settings.quality,
            max_long_side: self.settings.limit_long_side.then_some(self.settings.max_long_side),
            out_dir: out_dir.clone().unwrap_or_default(),
            limits: self.settings.limits(),
        };
        let total = items.len();
        #[cfg(not(target_arch = "wasm32"))]
        let rx = {
            let sources = self.docs.values().filter_map(|d| d.source.path().map(|p| p.to_path_buf())).collect();
            crate::export::start_export(gpu, items, settings, sources, ctx.clone())
        };
        #[cfg(target_arch = "wasm32")]
        let rx = {
            let _ = gpu;
            crate::export::start_export(items, settings, ctx.clone())
        };
        let started_name = self.base_name.clone();
        let started_name_epoch = self.name_epoch;
        self.export = Some(ExportJob {
            rx,
            total,
            entries: Vec::new(),
            out_dir,
            archive_stem,
            started_name,
            started_name_epoch,
        });
    }

    /// „Spakuj do ZIP” z okna raportu: pliki właśnie zapisane.
    pub(super) fn zip_last_export(&mut self) {
        let Some(report) = &self.report else { return };
        let Some(dir) = report.out_dir.clone() else { return };
        let archive_stem = report.archive_stem.clone();
        self.pending_save = report
            .entries
            .iter()
            .filter_map(|e| match e {
                super::ReportEntry::Saved { name, .. } => Some(dir.join(name)),
                super::ReportEntry::Failed { .. } => None,
            })
            .collect();
        let name = format!("{archive_stem}.zip");
        self.pickers.pick_save_target(SaveKind::ZipExport, name, Some(dir));
    }
}
