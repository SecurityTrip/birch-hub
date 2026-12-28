# Сборка пакетов Birch Hub

Сценарий берёт готовые бинарные файлы Cargo, собирает пакеты и проверяет их содержимое. Он не запускает Hub, установщики или обновления. Никаких прав на публикацию и закрытых ключей не требуется. Выпуск и подпись документов выполняются отдельно.

## CI

[Checks](../.github/workflows/checks.yml) запускает форматирование, Clippy и тесты на Windows, Linux и macOS для PR и изменений в `main`. При ручном запуске через **Run workflow** дополнительно создаются пакеты. Временные артефакты `stage-*` используются для сборки двух итоговых комплектов.

| Артефакт | Содержимое |
|---|---|
| `birch-hub-test-packages` | Windows x64 Setup, ZIP и полный пакет обновления, Linux x64 ZIP, macOS ARM64 и x64 DMG, общий список SHA-256 |
| `birch-hub-macos-qa-only` | ZIP с приложением для каждой архитектуры macOS и отдельный список SHA-256 |

Канал — `stable`. Версия берётся из `Cargo.toml`. Идентификатор Velopack — `BirchHub`, канал — `windows-x64-stable`. Идентификатор приложения macOS и имя файла Linux Desktop Entry — `io.github.securitytrip.birchhub`.

По умолчанию тестовые пакеты собираются без рабочих ключей. Для подготовки релиза запустите **Run workflow** на `main` с параметром `candidate`. Вместо тестового комплекта появится `birch-hub-release-candidate`. Задание проверяет открытые ключи `BIRCH_REGISTRY_TRUSTED_KEYS` и `BIRCH_HUB_TRUSTED_KEYS` из переменных репозитория и встраивает их вместе с резервными адресами GitHub Releases. Оба набора обязательны и не должны пересекаться.

При упаковке не используются Authenticode, Developer ID или нотарификация. Перед публикацией проверьте SHA-256 всех файлов, тег и коммит. В черновик перенесите только содержимое `birch-hub-release-candidate`. Оставьте macOS ZIP в QA. Сохраните SHA-256 самого списка сумм для Registry и [подписанного документа обновлений](update-feed.md). Успех CI подтверждает сборку и проверку пакетов. Установку, запуск, доступность интерфейса и самообновление проверяйте на целевых ОС отдельно. На macOS тесты Cargo выполняются на архитектуре раннера.

## Локальная упаковка

Из корня репозитория используйте Rust 1.100.0, стандартный каталог Cargo `target/` и Python 3.11+ без дополнительных модулей. Запускайте команды своей ОС. Для каждой платформы сценарий создаёт новый каталог `target/hub-packages/<платформа>/` с файлами и контрольными суммами. При повторной сборке предварительно сохраните предыдущий каталог под другим именем.

### Windows x64

Нужны MSVC и CLI `vpk` версии из [velopack-version](velopack-version). В CI инструмент загружается через .NET SDK во временный каталог раннера. Для локальной сборки подготовьте тот же CLI заранее. Если `vpk.exe` уже доступен в PATH, достаточно следующих команд.

```powershell
cargo build --release --locked --bin birch-hub --target x86_64-pc-windows-msvc
python packaging/package.py windows-x64
```

Путь к отдельному CLI можно передать параметром `--vpk C:\tools\vpk.exe`. Упаковщик проверяет совпадение закреплённой версии с Rust SDK в `Cargo.lock`. ZIP содержит `birch-hub.exe` и лицензии. Установку через Setup и распаковку ZIP тестируют раздельно.

### Linux x64

Список библиотек для GPUI приведён в шаге **Install Linux desktop development libraries** в [CI](../.github/workflows/checks.yml).

```bash
cargo build --release --locked --bin birch-hub --target x86_64-unknown-linux-gnu
python3 packaging/package.py linux-x64
```

ZIP сохраняет право запуска `birch-hub`. Для использования приложенного файла `.desktop` бинарный файл должен быть доступен в PATH.

### macOS

Нужны Xcode Command Line Tools и соответствующие цели Rust. Можно собрать одну архитектуру или обе. Сценарий сверяет архитектуру через `lipo`, создаёт `Birch Hub.app`, проверяет Info.plist, локальную подпись ad hoc, ZIP и целостность DMG. Образ содержит ссылку на Applications. При упаковке образ не монтируется.

```bash
cargo build --release --locked --bin birch-hub --target aarch64-apple-darwin
python3 packaging/package.py macos-arm64
cargo build --release --locked --bin birch-hub --target x86_64-apple-darwin
python3 packaging/package.py macos-x64
```

## Сводная проверка

Поместите четыре каталога из одной сборки в `target/hub-packages/` и выполните `python packaging/package.py collect`. Сценарий сверяет байты каждого пакета с исходным списком сумм. Отсутствие файла, несовпадение суммы или уже существующий итоговый каталог прерывает сборку.

- `combined/` содержит шесть файлов и `birch-hub-0.1.0-SHA256SUMS.txt` для версии 0.1.0. В список попадают имена без путей, разделитель из двух пробелов и переводы строк LF.
- В каталог установщиков v2 подходят только `windows-x64-setup.exe`, `windows-x64.zip`, `linux-x64.zip`, `macos-arm64.dmg` и `macos-x64.dmg` с префиксом `birch-hub-0.1.0-`.
- `birch-hub-0.1.0-windows-x64-full.nupkg` нужен только для отдельного манифеста самообновления Hub. SHA-256 берётся из сводного списка. Команда `collect` выводит также размер и SHA-1 для Velopack.
- В `macos-qa/` остаются оба macOS ZIP и их собственный список сумм. Текущий импортёр Birch Registry отклоняет macOS ZIP в метаданных релиза и в основном списке сумм. Не смешивайте эти каталоги.

Контрольные суммы позволяют проверить целостность байтов. Для выпуска потребуются проверка происхождения пакетов и отдельное подписание документов Registry и Hub.
