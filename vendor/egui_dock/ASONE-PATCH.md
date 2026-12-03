# egui_dock 0.21.1 – łatka AsOne

Kopia `egui_dock` 0.21.1 z crates.io (licencja MIT, plik `LICENSE`), podpięta w głównym
`Cargo.toml` przez `[patch.crates-io]`.

Zmiany w stosunku do oryginału:

1. **Pasek zakładek pod treścią liścia zamiast nad nią:**
   - `TabViewer::tab_bar_at_bottom(&self, tabs) -> bool` (domyślnie `false`) – decyzja dla każdego liścia;
   - `show_leaf` układa liść od dołu (`Layout::bottom_up`), więc pasek trafia na dół, a treść zakładki nad niego;
   - zakładki mają wtedy zaokrąglone dolne rogi, linia oddzielająca i „łącznik” aktywnej zakładki
     są rysowane u góry paska, a ukryta krawędź ramki treści jest na dole.

2. **Elastyczna szerokość zakładek, lista nadmiarowych zakładek (`»`) i kontrastowy pasek przewijania:**
   - `TabViewer::tab_width_bounds(&self, tab) -> Option<(f32, f32)>` – górny limit szerokości oraz proporcjonalne zwężanie zakładek do szerokości minimalnej (z ucinaniem z `…`) przed pojawieniem się przewijania;
   - `TabViewer::popup_title`, `TabViewer::overflow_button_tooltip` i `TabViewer::fit_title` + przycisk `»` po prawej stronie przepełnionego paska zakładek (otwierający listę wszystkich zakładek liścia) oraz automatyczne przewijanie paska przy zmianie aktywnej zakładki;
   - `TabBarStyle::{right_padding, scroll_bar_bg_fill, scroll_bar_handle_fill, scroll_bar_handle_active_fill, scroll_bar_handle_stroke}` – odstęp od sąsiedniego panelu, klikalne korytko paska przewijania oraz kontrastowy uchwyt z obwódką `1 px`.

Miejsca zmian oznaczone komentarzem `[AsOne]` oraz polem `DockArea::tab_bar_bottom`.
Przy aktualizacji egui_dock: przenieść te kilka zmian albo usunąć łatkę, jeśli upstream doda
te opcje.
