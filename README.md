# AsOne – zdjęcia produktowe do internetu

Lekki edytor (Rust + `wgpu` + `egui_dock`) do jednego zadania: szybko przygotować paczkę ~10 zdjęć
produktu do publikacji w sieci. Kadr, marginesy, białe tło, kwadrat 1:1, usuwanie tła (lokalny
model AI, gumka, prostokąt), nazwy przyjazne dla URL i eksport do Progressive JPEG (albo PNG /
WebP z przezroczystością) bez metadanych, z limitami pilnowanymi przy każdym zapisie.

Interfejs po polsku albo po angielsku – według języka systemu (zmiana: Preferencje › Interfejs ›
Język / Language); motyw jasny albo ciemny – jak w systemie. English: [README.en.md](README.en.md).

## Pobierz

Najnowsza wersja – wybierz swój system:

| System | Pobierz |
|---|---|
| **Windows** | [x86_64 (64-bit)](https://asone.lmk.one/pobierz/windows-x86_64/) · [ARM64](https://asone.lmk.one/pobierz/windows-arm64/) – rozpakuj i uruchom `asone.exe` |
| **macOS** | [Apple Silicon (M1 i nowsze)](https://asone.lmk.one/pobierz/macos-arm64/) · [Intel](https://asone.lmk.one/pobierz/macos-x86_64/) |
| **Linux** | [AppImage x86_64](https://asone.lmk.one/pobierz/linux-x86_64/) · [AppImage ARM64](https://asone.lmk.one/pobierz/linux-aarch64/) · [Flatpak x86_64](https://asone.lmk.one/pobierz/flatpak-x86_64/) · [Flatpak ARM64](https://asone.lmk.one/pobierz/flatpak-aarch64/) |
| **Android** | [APK](https://asone.lmk.one/pobierz/android/) (telefony, tablety) · [APK x86_64](https://asone.lmk.one/pobierz/android-x86_64/) (emulatory, Chromebooki) · [repozytorium F-Droid](https://asone.lmk.one/) |
| **FreeBSD** | [x86_64 (tar.gz)](https://asone.lmk.one/pobierz/freebsd/) |
| **Przeglądarka** | [asone.lmk.one/app](https://asone.lmk.one/app/) – bez instalacji |

Wszystkie pliki i wcześniejsze wersje: [Releases](https://github.com/LucasTerg/AsOne/releases).
Strona <https://asone.lmk.one/> sama rozpoznaje system i podsuwa właściwy plik.
Film o programie (w przeglądarce): <https://asone.lmk.one/promo/>.

![AsOne: lista zdjęć, otwarte zdjęcie po usunięciu tła i kadrowaniu, panel narzędzi](docs/screenshots/edytor.png)

## Przykład

Z lewej zdjęcie źródłowe, z prawej plik zapisany przez AsOne: usunięte tło (lokalny model RMBG),
kadr do obiektu, kwadrat 1:1, ramka 5 px, białe tło i nazwa z wklejonej nazwy produktu
(`Kubek-ASONE-Classic-1.jpg`, `-2.jpg`, …).

![Przed i po: zdjęcia kubka i lampki na szarym tle oraz te same produkty wykadrowane na białym tle](docs/screenshots/przed-po.png)

| Eksport z zakładek | Ekran startowy (jasny motyw) |
|---|---|
| ![Okno „Eksport zakończony” z listą zapisanych plików, ich rozmiarem i jakością](docs/screenshots/eksport.png) | ![Ekran startowy z przyciskami Dodaj zdjęcia i Dodaj folder oraz ostatnio otwieranym folderem](docs/screenshots/start-jasny.png) |

Przykładowe zdjęcia: `apps/asone/assets/sample/`.

## Wydania i aktualizacje

AppImage aktualizuje się sam: sprawdza nową wersję przy starcie (wyłączenie:
Preferencje › Interfejs) i w menu Pomoc › Sprawdź aktualizacje; pobrany plik jest sprawdzany sumą SHA-256
i zastępuje stary pod tą samą nazwą – skróty w menu, na pulpicie i w Steam dalej działają (bieżąca wersja:
Pomoc › O programie).
Ma też wbudowaną informację o aktualizacji dla AppImageUpdate / GearLever (zsync – tylko zmienione części).

Linux pod Waylandem: AsOne otwiera okno przez XWayland (X11), bo tylko tak działa przeciąganie plików
z menedżera plików na program; `ASONE_WAYLAND=1` – czysty Wayland (bez przeciągania).

Gotowe pliki są w [Releases](https://github.com/LucasTerg/AsOne/releases): Linux (AppImage,
Flatpak, tar.gz; x86_64 i aarch64), Windows (x86_64, ARM64), macOS (Apple Silicon, Intel),
FreeBSD, Android (APK) i wersja web. Buduje je GitHub Actions (`.github/workflows/release.yml`)
po wypchnięciu tagu: `git tag v0.1.1 && git push origin v0.1.1`.

W przeglądarce, bez instalacji: <https://lucasterg.github.io/AsOne/app/> (WebGPU albo WebGL2).

Android: własne repozytorium F-Droid na GitHub Pages – <https://lucasterg.github.io/AsOne/>
(w aplikacji F-Droid: Ustawienia › Repozytoria › + › zeskanuj kod QR).

<img src="packaging/fdroid/qr.svg" width="200" alt="Kod QR repozytorium F-Droid AsOne">

`https://lucasterg.github.io/AsOne/fdroid/repo?fingerprint=74B23E2A2688B820B1CB70B47D702F16BC7CFB1F129AF377D7FD11A92BF33E3E`

Workflow dokłada do niego APK i odświeża wersję web przy każdym
wydaniu (`packaging/fdroid/update-repo.sh`, gałąź `gh-pages`, własna domena w `packaging/pages/CNAME`),
jeśli są ustawione sekrety
`ANDROID_KEYSTORE_BASE64` i `ANDROID_KEYSTORE_PASSWORD` (stały klucz podpisu – inaczej aktualizacje
się nie zainstalują). Bez F-Droid: [Obtainium](https://github.com/ImranR98/Obtainium) z adresem
tego repozytorium pobiera APK prosto z Releases.

APK lokalnie (Podman, Android SDK/NDK, Java 17+; ustawienia w nagłówku skryptu):
`packaging/android/build-local.sh` → `dist/AsOne-<wersja>-android-arm64.apk` (i `-x86_64.apk`), instalacja `adb install -r …`.

## Struktura

| Ścieżka | Co to jest |
|---|---|
| `crates/asone-core` | Rdzeń bez GUI: `naming` (slug + numeracja), `edits` (kadr, marginesy, tło, maska), `imageio` (dekodowanie z orientacją EXIF, Lanczos3), `compose` (kompozycja CPU), `jpeg` (MozJPEG / `jpeg-encoder`), `finish` (limity 3000×3600 / 3 MB), `autocrop`, `archive` (ZIP, PDF), `batch` (eksport wsadowy z ochroną oryginałów). |
| `apps/asone` | Aplikacja okienkowa: `app/` (stan, panele, inspektor, pliki), `document.rs`, `renderer.rs` + `shader.wgsl`, `canvas.rs`, `tabs.rs`, `export.rs`, `loader.rs`, `ai.rs` (RMBG przez ONNX Runtime), `titlebar.rs`, `prefs.rs`, `settings.rs`, `theme.rs`, `platform.rs`, `web.rs`; wersja web: `index.html`, `web/loader.mjs`. |
| `packaging/linux` | AppImage i Flatpak: `package.sh`, `AppRun`, `.desktop`, metadane AppStream, ikony. |
| `apps/asone-cli` | `asone-cli`: `export`, `names`, `inspect`, `mcp` (serwer MCP na `rmcp`). |

## Przepływ pracy

1. Przeciągnij zdjęcia (JPG, PNG, WebP, AVIF, TIFF, BMP; albo folder) na okno → **Lista plików**.
   Widok: *Miniatury* (suwak rozmiaru, Ctrl + kółko, nazwy pod miniaturą albo bez), *Lista*
   (miniatura i pełna, zawijana nazwa) lub *Szczegóły* (tabela: nazwa, wymiary, rozmiar, typ).
2. Kliknij miniaturę → zdjęcie otwiera się w osobnej zakładce `#1`, `#2`, … (ponowny klik zamyka
   zakładkę). „Odznacz” zamyka wszystkie zakładki, „Wyczyść listę” usuwa zdjęcia z listy.
3. Wklej nazwę (przycisk „Wklej”) według wzoru Nazwa-MARKA-Model, np. `Kubek ASONE Classic` →
   `Kubek-ASONE-Classic-1.jpg`, `-2.jpg`, …
   („Start nr” zmienia pierwszy numer). Menu kontekstowe zdjęcia › **Dopisz wersję**: `-ver2`
   (zwykle), `-ver3`, `-ver4`, `-ver5` → `Kubek-ASONE-Classic-2-ver2.jpg`.

   ![Menu kontekstowe miniatury › Dopisz wersję z zaznaczonym -ver2; miniatura z plakietką ver2, zakładka i panel z nazwą Kubek-ASONE-Classic-2-ver2.jpg](docs/screenshots/ver2.png)
4. Przeciągnij miniatury na liście albo zakładki, żeby zmienić kolejność – numeracja przelicza się od razu.
5. Kadruj (C), dodaj marginesy, białe tło, „Dopasuj do kwadratu 1:1”, usuń tło gumką (E) lub prostokątem (M).
6. **Zapisz z zakładek (N)** albo `Ctrl+S` – eksport tylko otwartych zakładek, w ich kolejności.
   Albo **Zmień tylko nazwę** – bez nowych JPG: pliki otwartych zakładek dostają na dysku nowe
   nazwy (w swoich folderach, rozszerzenie zostaje), po podglądzie zmian.

Domyślny folder zapisu to `web/` obok zdjęć (zmiana: przycisk „Folder” w górnym pasku; ikonka obok
wraca do domyślnego, a jego nazwę zmienia się w Preferencjach › Eksport i limity).
Eksport nigdy nie modyfikuje ani nie nadpisuje oryginałów; „Zmień tylko nazwę” zmienia wyłącznie
ich nazwy i nie nadpisuje istniejących plików.

Format eksportu wybiera się na górnym pasku (JPG / PNG / WebP) albo w Preferencjach › Eksport i limity.
PNG i WebP (bezstratny) zachowują przezroczystość: po usunięciu tła i odznaczeniu „Białe tło”
usunięte tło i marginesy są w pliku przezroczyste. Limity działają tak samo, tylko bez obniżania
jakości – za duży plik jest zmniejszany.

**Zapisz** (menu pod prawym przyciskiem na zdjęciu, desktop) – świadomy wyjątek od zasady wyżej:
zapisuje kadr, marginesy, tło i warstwę do otwartego pliku na dysku, pod jego obecną nazwą i w jego
formacie (JPG, PNG, WebP, TIFF, BMP; AVIF – tylko przez eksport). Przydaje się, gdy trzeba przerwać
pracę w połowie. Nowa wersja jest najpierw w całości zapisywana obok, potem poprzednia trafia do
systemowego kosza, a zdjęcie wczytuje się z dysku od nowa. Gdy kosz nie działa (np. dysk bez kosza),
nic nie jest nadpisywane. Na czas zapisu edycja zdjęcia i zmiana nazw są zablokowane.

**Ustawienia › Preferencje**: *Interfejs* (język: jak w systemie, polski albo angielski; 17 motywów z „Jak w systemie” – jasny albo ciemny według ustawień systemu, w tym Sepia, kolor
płótna, skala interfejsu − / +, zakładki zdjęć na górze lub na dole, na zakładce pełna nazwa albo
tylko numer `#1`, pasek menu: płaski z linią, połysk albo bez efektu, systemowy pasek tytułu, jedno
okno programu – zdjęcia otwierane z menedżera plików, gdy AsOne już działa, trafiają do otwartego
okna zamiast do nowego (domyślnie wyłączone), „Ukryj”), *Eksport i limity* (format plików; maks. 3000 ×
3600 px i 3 MB, pilnowane przy każdym zapisie – najpierw spada jakość, potem wymiary; min. bok
500 px – mniejsze zdjęcia są dopełniane białym tłem, nie da się ustawić mniej; ramka przy
zmniejszaniu – gdy duże zdjęcie trzeba zmniejszyć do limitu, ramka / marginesy do 100 px zostają
w pliku w pełnych pikselach, np. 5 px, a zmniejsza się samo zdjęcie; domyślnie włączona),
*Usuwanie tła (AI)*. **Ustawienia › Ukryj** chowa: Edytuj w GIMP, Usuń z dysku, Inspekcja tła,
Maska aktywna (ta i tak pokazuje się tylko dla PNG z przezroczystością albo po edycji maski), wybór
formatu na górnym pasku (wtedy zawsze obowiązuje format z Preferencji).

**Prawy panel › Metadane**: skąd jest plik (adres pobrania zapisany przez przeglądarkę), prawa
autorskie i licencja (w tym rozpoznanie banków zdjęć), oznaczenia AI (IPTC, C2PA, program, parametry
PNG), GPS i dane osobowe, a pod spodem pełne EXIF / XMP / IPTC / teksty PNG. „Zapisz z zakładek”
usuwa wszystkie metadane.

**Edycja › Cofnij / Ponów** (też przyciski na pasku narzędzi): osobna historia każdego zdjęcia –
kadr, marginesy, tło, gumka, wycinanie prostokątem, usunięcie tła AI. Jeden krok = jedna czynność
(np. całe pociągnięcie gumką); z maski zapamiętywany jest tylko zmieniony fragment.

**Wklej smartfon** (Szybkie operacje albo prawy przycisk na zdjęciu): z lewej dochodzi 500 px
białego tła, a w nim zdjęcie smartfona ze schowka (obraz albo skopiowany plik) lub z pliku –
warstwa do przesunięcia i skalowania myszką (narzędzie Przesuwanie, rogi = rozmiar) albo polami
w sekcji „Smartfon (warstwa)”; trafia do zapisanego JPG. **Spłaszcz zdjęcie** (sekcja Smartfon albo
prawy przycisk) scala zdjęcie, marginesy, smartfon i usunięte tło w jeden obraz – potem kadr obejmuje
całość; „Przywróć oryginał” wczytuje plik od nowa.

**Ekran startowy** (pusta lista): Dodaj zdjęcia / Dodaj folder i **Ostatnie** – kafelki ostatnio
otwieranych folderów (miniatura pierwszego zdjęcia, ścieżka, liczba zdjęć); kliknięcie wczytuje
folder, prawy przycisk – „Usuń z ostatnich”. Przyciski i widok listy plików (Miniatury / Lista /
Szczegóły, rozmiar, nazwy) są w osobnej zakładce **Opcje listy** – nad listą, do przeciągnięcia
w inne miejsce. Na telefonie (Android) ekran startowy to tylko dwa duże przyciski – Dodaj zdjęcia
i Dodaj folder (systemowe okno folderu) – a lista, opcje i zdjęcia są zakładkami na jednym pasku,
na całą szerokość ekranu. Zdjęcia można też wysłać z innej aplikacji: **Udostępnij → AsOne**
(Galeria, przeglądarka, komunikator); tekst zaznaczony na stronie i udostępniony tak samo trafia do
pola nazwy. Na komputerze zdjęcia i nazwę produktu ze strony przysyła dodatek AsOne do przeglądarki
(Chrome, Brave, Chromium): Ustawienia › Preferencje › **Dodatki przeglądarki** – „Odbieraj zdjęcia
z przeglądarki”, a w Opcjach dodatku „Połącz z AsOne” (AsOne zapyta o zgodę). Na Linuksie i FreeBSD
„Zainstaluj mostek na stałe” w tej samej sekcji sprawia, że zdjęcia docierają także przy zamkniętym AsOne
(szczegóły: [docs/integracje.md](docs/integracje.md#mostek-na-stałe)).

**Zewnętrzne dodatki** (komputer): Ustawienia › Preferencje › **Zewnętrzne dodatki** › Załaduj… – plik `.asone`
z dodatkiem. AsOne sprawdza jego podpis bez internetu i ładuje tylko dodatki podpisane zaufanym kluczem; tryb
dewelopera pozwala ładować własne, niepodpisane dodatki z folderu. Jak napisać i spakować dodatek:
[docs/zewnetrzne-dodatki.md](docs/zewnetrzne-dodatki.md).

**Narzędzia AI** (panel narzędzi, zakładki – każde narzędzie można wyłączyć w Preferencjach, wtedy
znika z panelu i z menu zdjęcia):

- **LaMa** – retusz lokalnie, bez opłat: zaznacz kurz, rysę, napis albo metkę narzędziem M i kliknij
  „Usuń obiekt (LaMa)” (też pod prawym przyciskiem). Model Big-LaMa w ONNX (Apache-2.0, ok. 208 MB,
  [Carve/LaMa-ONNX](https://huggingface.co/Carve/LaMa-ONNX)) – Ustawienia › Preferencje › **Retusz
  (LaMa)**: opis, plik modelu, „Pobierz model”, „Używam retuszu LaMa”. Działa na Linux, Windows, macOS
  i Androidzie.
- **waifu2x** – powiększanie 2× / 4× lokalnie, bez opłat: ostre krawędzie bez jasnych obwódek,
  usuwanie artefaktów JPEG; rodzaj (zdjęcie / grafika) i odszumianie w zakładce. Model swin_unet z
  projektu [nunif](https://github.com/nagadomi/nunif) autora waifu2x – wariant (ok. 20 MB) pobiera się
  sam przy pierwszym użyciu. Kadr, marginesy i maska skalują się razem ze zdjęciem. Dłuższy bok do
  2000 px (na Androidzie 1000 px – telefon liczy kilka razy wolniej). Ustawienia › Preferencje ›
  **Powiększanie (waifu2x)**.
- **Replicate** – edycja poleceniem (niżej).

**Edycja AI (Replicate)** – panel „Edycja AI” albo prawy przycisk na zdjęciu: polecenie (własne
albo gotowe: białe tło z cieniem, usuń napisy / znaki wodne, popraw światło, usuń kurz, produkt we
wnętrzu) i FLUX.1 Kontext Pro (0,04 $ za obraz) lub Max (0,08 $). Wysyłany jest obraz z zakładki
(kadr, marginesy, smartfon), wynik (ok. 1 Mpx) zastępuje zdjęcie – „Przywróć oryginał” wraca do
pliku. Ustawienia › Preferencje › **Replicate (AI online)**: jeden przełącznik wyłącza wszystkie
płatne funkcje Replicate; klucz (`r8_…`) w polu, w `REPLICATE_API_TOKEN` albo w pliku
`~/.config/asone/replicate-token`. Bez klucza funkcje są ukryte.

**Prawy przycisk na zdjęciu**: smartfon (wklej / podmień / dopasuj / usuń), Usuń tło, Kadruj (auto),
Dopasuj do kwadratu, Ramka 5 px, Zeruj marginesy, Dopasuj widok, Cofnij / Ponów.

Szybkie operacje: Kadruj (auto), Ramka / Paski 5 px, Min. 500 px, Inspekcja tła (`I`), Start nr,
menu kontekstowe listy (otwórz plik/folder, GIMP, ZIP, PDF, wczytaj ponownie, usuń z dysku do
kosza lub trwale, usuń z listy / wszystkie z listy).

### Skróty

| Klawisz | Działanie |
|---|---|
| `H` / `C` / `E` / `M` | Przesuwanie / Kadrowanie / Gumka / Wycinanie prostokątem |
| kółko myszy | zoom w punkt kursora |
| `Spacja`+LPM, środkowy przycisk | przesuwanie widoku |
| `Ctrl+0` / `Ctrl+1` | dopasuj do okna / 100 % |
| `[` `]`, `Ctrl`+kółko (gumka) | rozmiar pędzla |
| LPM / PPM (lub `Alt`+LPM) | gumka: usuń / przywróć |
| PPM na zdjęciu | menu zdjęcia (poza gumką) |
| `Delete` / `Shift+Delete` / `Esc` | wytnij / przywróć zaznaczenie, odznacz |
| `Enter` lub dwuklik | zatwierdź kadr |
| `I` | inspekcja tła |
| `Ctrl+Z` / `Ctrl+Shift+Z` (`Ctrl+Y`) | Cofnij / Ponów |
| `Ctrl++` / `Ctrl+−` | skala interfejsu |
| `Alt+P/E/U/W/M`, `F10`, `←` `→`, `Esc` | menu Plik / Edycja / Ustawienia / Widok / Pomoc |
| `Ctrl+S` / `Ctrl+O` / `Ctrl+Q` | Zapisz z zakładek / Dodaj zdjęcia / Zakończ |

## Budowanie

```sh
cargo run --release -p asone            # aplikacja okienkowa
cargo run --release -p asone -- *.jpg   # od razu z plikami w zakładkach
cargo build --release -p asone-cli      # CLI + MCP
cargo test --workspace                  # testy (bez GPU)
packaging/linux/package.sh              # dist/AsOne-<wersja>-x86_64.AppImage + .flatpak
```

### Pakiety Linuksa

`packaging/linux/package.sh [appimage|flatpak|all]` buduje z tych samych binarek release:

- **AppImage** – jeden plik, `AsOne.AppImage --cli …` uruchamia `asone-cli` (np. dla MCP);
  przy pierwszym starcie dodaje skrót i ikonę do menu (`ASONE_NO_DESKTOP_INTEGRATION=1` wyłącza).
- **Flatpak** – `io.github.lucasterg.AsOne`, runtime `org.freedesktop.Platform 26.08`; potrzebne jest
  tylko polecenie `flatpak` (bez flatpak-buildera i SDK). Instalacja:
  `flatpak install --user dist/AsOne-<wersja>-x86_64.flatpak`. Uprawnienia: Wayland/X11, GPU, sieć
  (pobieranie modelu AI), foldery Obrazy / Pobrane / Dokumenty / Pulpit, odczyt katalogu autostartu
  (mostek na stałe) – bez wychodzenia poza piaskownicę (dlatego „Edytuj w GIMP” w Flatpaku tylko
  podpowiada, jak otworzyć plik).
- **Wtyczka WebGPU** (akceleracja GPU modeli AI, [niżej](#akceleracja-gpu)) – `packaging/linux/webgpu-ep.sh`
  pobiera przypiętą wersję z PyPI (z kontrolą SHA-256) do `usr/lib` w AppImage i Flatpaku, a w tar.gz
  obok programu; `WEBGPU_EP=0` buduje paczki bez niej (modele liczą się wtedy na CPU).

Wydania z GitHuba są budowane na Ubuntu 22.04 i wymagają tylko glibc ≥ 2.35 (np. Ubuntu 22.04,
Debian 12, Linux Mint 21); libstdc++ z GCC 13 potrzebna gotowej bibliotece ONNX Runtime jest dołączona
statycznie (`ORT_CXX_STDLIB=static=stdc++`). Lokalne budowanie na nowszym systemie działa bez tych
ustawień, ale binarka wymaga wtedy glibc z tego systemu.

MozJPEG to biblioteka C – potrzebny jest kompilator C (`cc`/`gcc`/`clang`/MSVC) i `cmake`.
Funkcja `nasm` włącza wstawki SIMD (szybsza kompresja), jeśli `nasm` jest zainstalowany:
`cargo build --release -p asone --features nasm`. Bez kompilatora C:
`--no-default-features` (czysto rustowy `jpeg-encoder`, też Progressive JPEG bez metadanych).

### Platformy

| System | Jak | Uwagi |
|---|---|---|
| **Linux** (x86_64, aarch64) | `cargo build --release -p asone` | Główna platforma. Wayland i X11, Vulkan, awaryjnie OpenGL. Okna wyboru plików przez portal XDG. |
| **FreeBSD** | jak Linux | Vulkan (Mesa), X11/Wayland. |
| **Windows** (x86_64, ARM64) | jak wyżej (MSVC) | DirectX 12 / Vulkan; ARM64 = laptopy ze Snapdragonem. |
| **macOS** (Apple Silicon, Intel) | jak wyżej (Xcode CLT) | Metal. |
| **Android** | `android/` (Gradle, powłoka Kotlin na GameActivity) + `libasone_app.so` z `cargo ndk`; lokalnie `packaging/android/build-local.sh` (Podman) | Zdjęcia z systemowego okna wyboru (Galeria, Pliki) i z „Udostępnij → AsOne” (zdjęcia, zaznaczona nazwa produktu), zapis do Galerii (`Pictures/AsOne`), nazwa przez okno z klawiaturą systemową, „Wklej” ze schowka; interfejs omija zegar, pasek gestów i wycięcie aparatu. Modele AI lokalnie, na procesorze: RMBG-1.4, LaMa, waifu2x (RMBG-2.0 – za duży na telefon); RMBG-3.0 (fal.ai) i edycja przez Replicate – online. |
| **Przeglądarka (wasm)** | `cd apps/asone && trunk serve --release` | WebGPU lub WebGL2. Pliki wrzuca się przeciąganiem / przyciskiem, wyniki trafiają do „Pobranych”. Kompresja: `jpeg-encoder` (MozJPEG to kod C). |
| **ChromeOS** | wersja **Linux** w „Środowisku programistycznym Linux” (Crostini) albo wersja przeglądarkowa | Osobny build nie jest potrzebny. W Crostini działa pełna wersja (D&D, foldery); bez akceleracji Vulkan `wgpu` przełącza się na OpenGL. Na Chromebookach ARM – target `aarch64-unknown-linux-gnu`. APK z Androida też zadziała, ale wersja Linux jest wygodniejsza. |

Sprawdzanie kompilacji na inne systemy (bez kompilatora C dla nich):

```sh
for t in x86_64-pc-windows-msvc aarch64-pc-windows-msvc aarch64-apple-darwin x86_64-unknown-freebsd \
         aarch64-linux-android wasm32-unknown-unknown aarch64-unknown-linux-gnu; do
  cargo check -p asone --target $t --no-default-features
done
```

## CLI

```sh
asone-cli names "Kubek ASONE Classic" -c 3
asone-cli inspect zdjecia/
asone-cli export -n "Kubek ASONE Classic" --max-long-side 1200 --margin 40 --square IMG_*.jpg
asone-cli export -n "buty" -o web --background "#FFFFFF" --crop 0.1,0,0.9,1 --json a.jpg b.png
asone-cli plugin pack moj-dodatek --key klucz.pem    # paczka .asone zewnętrznego dodatku
```

Pliki są numerowane w kolejności podania. Kod wyjścia: 0 – wszystko zapisane, 1 – część plików
z błędem, 2 – błąd użycia.

## MCP

```sh
cargo install --path apps/asone-cli --locked
claude mcp add asone -- asone-cli mcp --automation-read-root /praca/zdjecia --automation-write-root /praca/zdjecia
```

```json
{"mcpServers":{"asone":{"command":"asone-cli","args":["mcp","--automation-read-root","/praca/zdjecia","--automation-write-root","/praca/zdjecia"]}}}
```

| Narzędzie | Opis |
|---|---|
| `names_preview` | slug i lista nazw dla `base_name` + `count` (tylko odczyt) |
| `images_inspect` | format, wymiary po EXIF, przezroczystość, EXIF/ICC, rozmiar (tylko odczyt) |
| `render_preview` | podgląd PNG wyniku dla jednego zdjęcia z `options` (tylko odczyt) |
| `batch_export` | eksport `inputs` → `out_dir` (domyślnie `web`) z `options` |

`options`: `quality`, `max_long_side`, `margin`, `margin_top|right|bottom|left`, `square`,
`background` (`#RRGGBB`), `crop` (`[l, t, r, b]` w 0–1).

Zasady: dostęp do plików tylko pod podanymi katalogami (bez katalogu –
brak uprawnienia), ścieżki z `..` i dowiązania prowadzące na zewnątrz są odrzucane, nieznane
argumenty dają JSON-RPC `-32602`, błędy wykonania – `isError: true`. Eksport zastępuje tylko
wcześniejsze pliki `.jpg` o tych samych nazwach, nigdy oryginałów.

## Usuwanie tła AI

RMBG-1.4 i 2.0 lokalnie, przez ONNX Runtime (`ort`, wkompilowany statycznie) – zdjęcia nie są
nigdzie wysyłane. RMBG-3.0 – opcjonalnie online przez fal.ai (`apps/asone/src/fal.rs`).
Ustawienia › Preferencje › **Usuwanie tła (AI)**: wybór modelu, ścieżka pliku („Wybierz…”),
„Pobierz model” z paskiem postępu, klucz fal.ai.

| Model | Plik | Dostęp | RAM (szczyt) · czas na CPU |
|---|---|---|---|
| BRIA RMBG-1.4 | [model.onnx](https://huggingface.co/briaai/RMBG-1.4/resolve/main/onnx/model.onnx) (~176 MB) | publiczny | ~1 GB · ~1 s |
| BRIA RMBG-2.0 | [model.onnx](https://huggingface.co/briaai/RMBG-2.0/resolve/main/onnx/model.onnx) (~1 GB) | token Hugging Face (darmowy po rejestracji, <https://huggingface.co/settings/tokens>) + akceptacja licencji na stronie modelu | **~7,6 GB** · 15–20 s |
| BRIA RMBG-3.0 online | – (serwer [fal.ai `bria/rmbg-3`](https://fal.ai/models/bria/rmbg-3)) | klucz API fal.ai i kredyty: płatne za zdjęcie (0,018 USD wg cennika z 20.11.2026); **do zastosowań komercyjnych** | – · kilka–kilkanaście s |

Gdy oryginalne źródło (Hugging Face, unlimited.waifu2x.net) nie odda pliku, wydania z GitHuba pobierają
modele RMBG, LaMa i waifu2x z zapasowego serwera – tylko z sumą SHA-256 zgodną z
oryginałem (`apps/asone/src/mirror.rs`). Adres kopii jest podawany przy budowaniu (`ASONE_MODEL_MIRROR`,
sekret w GitHub Actions).

RMBG-3.0 to model dyfuzyjny 8 mld parametrów (karta graficzna ≥ 32 GB), więc działa tylko online:
AsOne wysyła zdjęcie (JPEG, dłuższy bok do 2048 px, bez metadanych) i dostaje maskę w rozmiarze
zdjęcia. Test (płatne zapytanie): `FAL_KEY=… cargo test -p asone fal_na_zywo -- --ignored`.

RMBG-2.0 (BiRefNet) jest bardzo pamięciożerny: przed każdym przebiegiem program sprawdza wolną
pamięć (RAM + swap) i zamiast dać się zabić systemowi (OOM) pokazuje komunikat z propozycją
RMBG-1.4. Model jest zwalniany z pamięci po 2 minutach bezczynności.

### Akceleracja GPU

Ustawienia › Preferencje › Usuwanie tła (AI) › **Akceleracja GPU** (domyślnie wyłączona) – wspólna
dla RMBG, LaMa i waifu2x; przy błędzie sterownika albo braku pamięci program sam wraca na CPU.

- **Windows** – DirectML, **macOS** – CoreML (wbudowane w ONNX Runtime).
- **Linux** – WebGPU (Dawn → Vulkan) przez wtyczkę ONNX Runtime `libonnxruntime_providers_webgpu.so`
  z pakietu [onnxruntime-ep-webgpu](https://pypi.org/project/onnxruntime-ep-webgpu/) (Microsoft, MIT;
  glibc ≥ 2.28, x86_64 i aarch64). Jest w paczkach AsOne (`../lib` albo obok programu), ładowana
  dopiero przy pierwszym użyciu GPU – program od niej nie zależy. Z systemu potrzebny jest tylko
  Vulkan (`libvulkan.so.1` i sterownik karty, np. Mesa). Przy budowaniu ze źródeł:
  `packaging/linux/webgpu-ep.sh target/release` albo `ASONE_WEBGPU_EP=/ścieżka/do/wtyczki.so`.
  Dawn pozwala na 16 buforów w shaderze, więc węzły `Split` z 16 i więcej wyjściami (w RMBG-2.0: 50)
  program wykrywa w pliku modelu i liczy na CPU, resztę na GPU.
- **Android** – tylko procesor. ONNX Runtime z oficjalnej paczki
  [onnxruntime-android](https://central.sonatype.com/artifact/com.microsoft.onnxruntime/onnxruntime-android)
  (Microsoft, MIT): do APK trafia sama `libonnxruntime.so` (`packaging/android/onnxruntime.sh`), bez
  części Javy z telemetrią; telemetria jest też wyłączona w kodzie. Na Pixelu 9 Pro akceleratory nie
  pomagały: NNAPI (TPU) nie przyjmuje modeli fp32, a WebGPU (GPU Mali) i XNNPACK liczyły wolniej od
  procesora. Modele leżą w prywatnym katalogu aplikacji wyłączonym z kopii zapasowej (`no_backup/models`).

Pomiar (Steam Machine: Radeon RDNA3 / Navi 33, 12 wątków CPU; wyniki zgodne z CPU – maski RMBG
co do bajtu, LaMa i waifu2x z różnicą najwyżej 1/255):

| Model | CPU | GPU (WebGPU) |
|---|---|---|
| RMBG-1.4 | 0,9 s | 0,16 s |
| RMBG-2.0 | 16 s | 10 s |
| LaMa | 7,3 s | 6,1 s |
| waifu2x ×2, 800×600 → 1600×1200 | 17 s | 4 s |

Domyślne miejsce: `~/.local/share/asone/models/`. Lokalne modele BRIA (RMBG-1.4, 2.0) są darmowe
do użytku niekomercyjnego; do zastosowań komercyjnych – umowa z BRIA albo RMBG-3.0 przez fal.ai
(na stronie modelu: „Commercial use”, trenowany wyłącznie na licencjonowanych danych). 

| Gdzie działa | RMBG-1.4 / 2.0 (lokalnie) | RMBG-3.0 (fal.ai) | Edycja AI (Replicate) |
|---|---|---|---|
| Linux, Windows, macOS | tak | tak | tak |
| FreeBSD | nie (brak ONNX Runtime) | tak | tak |
| Android | RMBG-1.4 tak (procesor), 2.0 nie | tak (klucz i polecenie w oknie systemowym) | tak |
| Przeglądarka | nie | tak (klucz zostaje w przeglądarce) | nie – Replicate blokuje zapytania ze stron WWW |
Test na prawdziwym modelu: `cargo test -p asone rmbg14 -- --ignored`; pomiar pamięci:
`ASONE_RMBG_MODEL=…/rmbg-2.0.onnx ASONE_RMBG_KIND=20 cargo test -p asone --release rmbg_pamiec -- --ignored --nocapture`.
Te same testy na GPU: `ASONE_GPU=1` (na Linuksie z `ASONE_WEBGPU_EP=…/libonnxruntime_providers_webgpu.so`).
Na telefonie (Android, przez `adb`): plik testów z `cargo ndk -t arm64-v8a test --release -p asone --lib --no-run`,
`libonnxruntime.so` z `packaging/android/onnxruntime.sh`, model i zdjęcie wgrane przez `adb push` do
`/data/local/tmp/…`, a w `adb shell`: `ORT_DYLIB_PATH=…/libonnxruntime.so ASONE_SAMPLE=…/zdjęcie.jpg
ASONE_RMBG14=…/rmbg-1.4.onnx ./asone_app-… --ignored rmbg14 --nocapture` (LaMa: `ASONE_LAMA=…`, `lama_na_zywo`).

## Ograniczenia

- Profile ICC (np. Display P3 z iPhone'a) nie są konwertowane do sRGB – są usuwane, więc kolory
  takich zdjęć mogą się lekko przesunąć.
- Każde otwarte zdjęcie trzyma teksturę z mipmapami i maskę w VRAM/RAM (~130 MB dla 24 Mpx).

## Licencja

Kod AsOne: **MIT albo Apache-2.0**, do wyboru – [LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE).

Modele AI pobierane w programie mają własne licencje: BRIA RMBG-1.4 i 2.0 – bez umowy z BRIA tylko
do użytku niekomercyjnego; RMBG-3.0 (fal.ai) i FLUX.1 Kontext (Replicate) – według warunków tych
usług; LaMa – Apache-2.0; waifu2x – projekt nunif (MIT).

Wtyczka WebGPU w paczkach dla Linuksa (onnxruntime-ep-webgpu, Microsoft) – MIT; licencje jej
składników (m.in. Dawn – BSD-3-Clause) są w `onnxruntime-ep-webgpu-ThirdPartyNotices.txt` obok
programu (tar.gz) albo w `share/doc/asone`.

## Wesprzyj projekt

Jeśli AsOne Ci się przydaje, możesz wesprzeć jego rozwój w Monero (XMR):

<img src="docs/monero-qr.png" width="180" alt="Kod QR – adres Monero do wsparcia AsOne">

`85EavPWB4WqT5vyEMypkS925jkYJ3ge1x9CM52XgAPqNeEsHgtjnTrJFkU69Pa2uMbVsmTPMR8hW9HSXht6uzQk98tGeTto`
