# Zasady dla modeli AI (Claude, Gemini, Codex i inni)

Ten plik czytają modele AI pracujące w repozytorium AsOne. Zasady obowiązują przy każdym commicie
i pull requeście.

## Stopka współautora AI – zawsze, z pełną nazwą modelu

Każdy commit przygotowany z pomocą modelu AI kończy się stopką `Co-Authored-By` z **pełną nazwą
modelu razem z wersją** – nie samym „Gemini” czy „Claude”:

```
Co-Authored-By: Gemini 4 Carbon <noreply@google.com>
Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

- Nazwa to model, który faktycznie przygotował zmianę (np. `Gemini 4 Carbon`, `Gemini 4 Neon`,
  `Claude Opus 5.5`). Adres e-mail wskazuje firmę: `noreply@google.com`, `noreply@anthropic.com`,
  `noreply@openai.com`.
- Okno **O programie › Modele** liczy modele właśnie z tych stopek (`apps/asone/build.rs`).
  Stopka bez wersji trafia tam jako ogólne „Gemini” i trzeba ją potem poprawiać ręcznie.
- Commity bez stopki albo z błędną poprawia się wpisem w `ai-coauthors.txt`
  (`<początek hasha>  <Firma> | <Model>`); taki wpis ma pierwszeństwo przed stopką.

## Telemetria – zawsze wyłączona

AsOne nie zbiera i nie wysyła żadnej telemetrii. Każdy cudzy składnik dodawany do programu
(biblioteka, środowisko uruchomieniowe, wtyczka, SDK, usługa) musi mieć telemetrię, analitykę
i automatyczne raporty błędów **jawnie wyłączone w kodzie** – także wtedy, gdy domyślna wersja
wydaje się jej nie mieć (inny build tej samej biblioteki może ją włączać), np.:

```rust
ort::init().with_name("asone").with_telemetry(false).build()   // ONNX Runtime
```

Jeśli składnika nie da się tak skonfigurować, opisz to w PR – decyduje opiekun projektu.
Połączenia z siecią tylko na wyraźne polecenie użytkownika (pobranie modelu, usługa online,
sprawdzenie aktualizacji z wyłącznikiem w Preferencjach).

Nasłuch na porcie (jedno okno programu, odbiornik dodatku przeglądarki) tylko na `127.0.0.1`,
z opcją w Preferencjach domyślnie wyłączoną, z losowym tokenem w pliku dostępnym tylko dla
właściciela (dodatek przeglądarki dostaje własny token dopiero po zgodzie użytkownika w oknie AsOne)
i z limitami rozmiaru oraz czasu – nigdy na innych adresach.

## Pull requesty

- Każdy PR przechodzi automatyczną kontrolę (`.github/workflows/pr.yml`: formatowanie, testy, clippy,
  WASM, znane luki w zależnościach) i recenzję CodeRabbit – uwagi poprawiać w tym samym PR.
- Przed commitem `cargo fmt` (ustawienia w `rustfmt.toml`; CI sprawdza `cargo fmt --all --check`).
- Nowe teksty interfejsu w `t!("…")` muszą mieć tłumaczenie w `apps/asone/src/i18n/en.rs`.
- Nowe opcje w ustawieniach domyślnie wyłączone; stare pliki ustawień muszą się nadal wczytywać.
- Nazwy plików zachowują wielkość liter wpisanej nazwy (wzór Nazwa-MARKA-Model).
- Do listy „Współtwórcy” w oknie O programie trafiają tylko osoby z przyjętym pull requestem.
