# История версий KinoLampa

Автор: `npantyukhin@gmail.com` • Лицензия: `MIT`

## `0.5.4`
- Первый публичный релиз **Kinolampa** (Windows + Android TV) под лицензией **MIT**.
- **Windows (`kinolampa.exe` / `Kinolampa-Setup-0.5.4.exe`):** нативный клиент на Rust + Slint + `libmpv` (аппаратное декодирование `d3d11va-copy,auto-copy` с откатом на `sw`) + встроенный `TorrServer` с дисковым кэшем и управлением кэшем, голосовой поиск Vosk, каталоги TMDB/Кинопоиск/CUB, поиск торрентов JacRed.
- **Android TV (`com.npantyukhin.kinolampa`):** нативный ТВ-клиент на Rust + Slint + Android NDK, навигация пультом, голосовой поиск, внешний плеер (Just Player / VLC / ViMu / MX / Kodi), профили CUB, прямая установка `TorrServe MatriX` и `Just Player` из Настроек.
