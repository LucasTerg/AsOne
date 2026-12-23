# Zewnętrzne dodatki

Zewnętrzne dodatki dokładają do AsOne funkcje, których nie ma w samym programie. Każdy dodatek to osobny folder,
a do instalacji jest jeden podpisany plik `.asone`. Plan całości i kolejne etapy są w zgłoszeniu
[#20](https://github.com/LucasTerg/AsOne/issues/20).

Ta wersja AsOne ładuje dodatki, sprawdza ich podpis i rozpoznaje dodatek przeglądarki, z którym dodatek
współpracuje. Kod dodatku (WebAssembly) uruchomi kolejna wersja.

## Ładowanie

**Ustawienia › Preferencje › Zewnętrzne dodatki › Załaduj…** – wybierz plik `.asone`. AsOne sprawdza podpis
bez internetu i zapisuje kopię paczki w swoim katalogu danych (`plugins` obok ustawień), więc pobrany plik można
potem usunąć. Paczka z tym samym identyfikatorem zastępuje starszą wersję.

Na liście przy każdym dodatku jest nazwa, wersja, identyfikator, kto go podpisał i stan. **Wyrzuć** usuwa dodatek
z AsOne (folderu autora nie rusza), a **Wczytaj ponownie** obok „Załaduj…” czyta pliki wszystkich dodatków od nowa.

Zwykłe wydania AsOne ładują tylko paczki podpisane zaufanym kluczem: opiekuna AsOne albo współautora dodatków.
Podpis nie decyduje o widoczności: podpisany dodatek może być na publicznej liście albo rozsyłany przez autora
tylko wybranym osobom.

### Tryb dewelopera

Przełącznik na dole sekcji. Z nim AsOne ładuje także:

- **folder dodatku** (**Załaduj folder…**) – AsOne czyta go na bieżąco z miejsca autora, więc po zmianie
  wystarczy **Wczytaj ponownie**;
- paczki bez podpisu albo podpisane kluczem spoza listy zaufanych.

Takie dodatki są na liście oznaczone jako niepodpisane albo z nieznanym kluczem. Po wyłączeniu trybu zostają na
liście, ale nie działają. Paczka bez zaufanego podpisu nie zastępuje dodatku podpisanego zaufanym kluczem –
żeby testować własną wersję, najpierw go wyrzuć. W paczce z podpisem zmieniony, dodany albo usunięty plik dodatku
psuje podpis i jest błędem zawsze, także w trybie dewelopera (paczka bez pliku `asone-addon.sig` jest po prostu
niepodpisana).

## Folder dodatku

```text
moj-dodatek/
├── asone-addon.json   opis dodatku
└── dodatek.wasm       kod (nieobowiązkowy)
```

Do paczki trafiają tylko `asone-addon.json` i plik z pola `code`. Inne pliki folderu (źródła, `*.local.json`
z własnymi ustawieniami) zostają u autora.

### `asone-addon.json`

```json
{
  "format": 1,
  "id": "kontrola-jakosci",
  "name": "Kontrola jakości",
  "version": "0.1.0",
  "code": "dodatek.wasm",
  "api": 1,
  "browser": { "chrome_id": "abcdefghijklmnopabcdefghijklmnop" },
  "export": {
    "format": "jpeg",
    "max_bytes": 3145728,
    "min_size": [800, 800],
    "max_size": [2000, 2000],
    "file_name": "{n}.jpg"
  },
  "network": ["https://dav.example.org"]
}
```

| Pole | Wymagane | Opis |
|---|---|---|
| `format` | tak | Wersja pliku: `1`. Wyższy numer oznacza dodatek dla nowszego AsOne. |
| `id` | tak | Stały identyfikator: małe litery a–z, cyfry i myślniki, do 64 znaków. Ten sam `id` = ten sam dodatek. |
| `name` | tak | Nazwa na liście, do 60 znaków. |
| `version` | tak | Same cyfry i kropki, np. `0.1.0`. |
| `code` | nie | Ścieżka pliku `.wasm` w folderze dodatku. |
| `api` | razem z `code` | Wersja interfejsu kodu: `1`. |
| `browser.chrome_id` | nie | Identyfikator dodatku przeglądarki (32 litery a–p), z którym ten dodatek współpracuje. Przy „Połącz z AsOne” okno zgody pokazuje wtedy nazwę dodatku z paczki. |
| `export` | nie | Profil eksportu dla zdjęć od tego dodatku (kolejny etap): `format` (`jpeg`, `png`, `webp`), `max_bytes`, `min_size`, `max_size`, `file_name` z `{n}` w miejscu numeru. |
| `network` | nie | Adresy `https://host[:port]`, z którymi dodatek chce się łączyć (kolejny etap), najwyżej 20. |

Nieznane pola są błędem – AsOne pokazuje komunikat zamiast zgadywać.

## Paczka i podpis

Paczki buduje i podpisuje `asone-cli` (z tego repozytorium):

```sh
mkdir -m 700 -p ~/klucze                              # folder tylko dla Ciebie
asone-cli plugin keygen ~/klucze/asone-podpis.pem      # raz: nowy klucz, wypisuje klucz publiczny
asone-cli plugin pack moj-dodatek --key ~/klucze/asone-podpis.pem
asone-cli plugin check kontrola-jakosci-0.1.0.asone   # opis, pliki i kto podpisał
asone-cli plugin pack moj-dodatek -o test.asone       # bez --key: paczka bez podpisu, tylko tryb dewelopera
```

- **Klucz prywatny** jest tylko dla właściciela: na Linuksie i macOS plik dostaje prawa `600`, w Windows trzymaj go
  w folderze dostępnym tylko dla Ciebie (np. w swoim profilu). Nie trafia do żadnego repozytorium – zrób jego kopię
  zapasową. Ten sam zapis (PKCS#8 w PEM) tworzy `openssl genpkey -algorithm ed25519`.
- **Klucz publiczny** (64 znaki szesnastkowe) dopisuje się do listy zaufanych w
  `crates/asone-core/src/plugin.rs` (`TRUSTED_KEYS`).
- **Paczka** to ZIP bez kompresji: pliki dodatku i `asone-addon.sig`. Podpis Ed25519 obejmuje listę plików ze
  skrótami SHA-256 (wiersze `skrót  ścieżka`, jak w `sha256sum`), więc każda zmiana pliku go psuje. Ta sama treść
  daje ten sam plik paczki.

Dodatek do podpisu zaufanym kluczem: przyślij folder albo źródła do opiekunów. Przed podpisaniem sprawdzamy kod
i uprawnienia dodatku.
