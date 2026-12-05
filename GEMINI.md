# Gemini w repozytorium AsOne

Pełne zasady: [AGENTS.md](AGENTS.md). Najważniejsza dla każdego commitu:

Każdy commit kończy się stopką z **pełną nazwą modelu z wersją** – nie samym „Gemini”:

```
Co-Authored-By: Gemini 4 Carbon <noreply@google.com>
```

(Jeśli pracuje inny model Gemini, wpisz jego dokładną nazwę, np. `Gemini 4 Neon`.)

Okno **O programie › Modele** liczy modele z tych stopek; stopka bez wersji wymaga potem ręcznej
poprawki w `ai-coauthors.txt`.

Każdy cudzy składnik dodany do programu ma **jawnie wyłączoną telemetrię** w kodzie
(np. `ort::init().with_telemetry(false)`) – szczegóły w AGENTS.md.
