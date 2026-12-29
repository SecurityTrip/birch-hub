# Birch Hub

English · [Русский](README.ru.md)

Birch Hub 0.1.1 is a standalone desktop launcher for Birch tools, built with Rust, GPUI and [Birch Kit](https://github.com/SecurityTrip/birch-kit/commit/8990a34241d4b0473ddb51158a89aee4b2aa03e9). No account is required. Removing Hub leaves the editor and its profile intact.

- Discover an installed Birchpad, launch it, and view stable releases and compatible packages from the signed [Registry](https://github.com/SecurityTrip/birch-registry/commit/c72327af11c6c35b20ba84f4cb4ad149fe4d0f19).
- Switch English/Russian and Birch/Forest themes. Use Tab, Enter, Space, Escape and Ctrl+R or Cmd+R.
- On Windows, Hub starts in the notification area. A single click toggles a compact panel beside the icon on the corresponding display. Closing the panel or clicking elsewhere leaves Hub and any transfer running. Escape on the main list hides the panel. Escape in details returns to the list.
- Launching Hub again opens the existing process. Right-click the icon to open Hub, launch the editor, refresh the list or quit. Hub refreshes the list hourly.
- On macOS and Linux, or if tray creation fails, the standard desktop window is available and closing it exits the application.
- Installing Birchpad on Windows x64 still requires you to confirm the download and then run Setup. Other formats use the release page for manual installation. Current Birchpad installations keep their own update channel.

## Windows sign-in and Hub updates

The Windows x64 Setup edition starts in the system tray by default when you sign in. Expand the **Birch Hub** card and turn off **Start in the tray at Windows sign-in** to disable it for your account. This choice survives app updates. Windows can also disable the entry in Task Manager. Hub respects that restriction even when its own switch is on. Uninstalling removes Hub’s startup entry. Starting at sign-in leaves the panel closed even if another Hub instance is already running.

On a normal start, the installed Hub checks its own signed update feed. When a newer stable Windows x64 package is available, Hub downloads and verifies it, applies it without a prompt and restarts in the tray. An hourly or manual refresh only updates the list. If the live check fails, Hub will not automatically install a cached offer. You can retry manually or restart Hub. The startup switch only controls sign-in.

The first upgrade from 0.1.0 requires the existing manual confirmation. Automatic updates start with 0.1.1. Portable copies, macOS and Linux retain manual updates and do not register for sign-in.

**Development status.** Without configured publisher keys, the corresponding feed stays off. A fresh build can discover and launch local applications and open the official release page on request. The online installation and self-update paths need signed releases and a separate test of the real installers on isolated systems. Hub never reports the list of installed applications.

## Installation statistics

By default, a running Hub sends three fields to `https://api.birchpad.ru/v2/products/birch-hub/activity`. They are a random UUID v4 for the Hub profile, Hub version and platform. The report excludes the list of apps, file paths and editor ID. The service stores the ID, current version, platform and the times of the first and most recent reports.

The first attempt can occur after 30 seconds, with at most one attempt per UTC day. Catalog and update requests are independent. Reports never go to GitHub. Debug builds and the `--status`, `--offline` and `--demo` modes send no statistics.

Expand **Birch Hub** and turn off **Installation statistics**. This removes the local ID from `statistics.json` in the Hub profile. Past reports still count on the server. Turning it back on creates a fresh ID. To disable reports before the first launch, create this file with `{"enabled":false}` in advance.
The Hub profile is in `%LOCALAPPDATA%\BirchHub\profile` on Windows, `~/Library/Application Support/BirchHub` on macOS and `$XDG_DATA_HOME/birch-hub` (default `~/.local/share/birch-hub`) on Linux.

### Offers from the editor

On Windows x64, the editor can create a temporary offer receipt in `%LOCALAPPDATA%\Birch\HubOffer\v1.json` if its own statistics are enabled. With statistics on, Hub can report when the user opens the panel or launches the editor from Hub within seven days. Starting in the system tray alone does not count as opening the panel.

Each `POST https://api.birchpad.ru/v2/products/birch-hub/conversion` contains a random per-offer ID, source (automatic or Help), editor version, platform and event name. No persistent installation IDs are included. The service counts each action once per offer and keeps aggregate results after the measurement window. The Hub statistics switch controls both types of Hub reports.

## Build and test

Use the toolchain specified in `rust-toolchain.toml`. See [CI](.github/workflows/checks.yml) for Linux packages. Windows requires the MSVC build tools and Windows SDK.

```sh
cargo run --locked
cargo run --locked -- --show
cargo run --locked -- --offline --status
cargo run --locked -- --demo
cargo fmt --all --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

`--show` opens the panel immediately. A second launch does not change the mode or profile of the running instance. `--status` prints a short summary without opening a window. `--offline` disables network requests and web links. `--demo` is only available in debug builds. It uses the [test fixtures](tests/fixtures/README.md) and fixed time with no real application launches or downloads. The optional `ui-driver` feature enables GPUI Kit test automation in debug builds. Never distribute a build with the driver enabled.

[Packaging](packaging/README.md) covers Windows Setup, ZIP, full self-update package, Linux ZIP and macOS disk images. The CI package job is manual. It never creates a release or signs production artifacts. See [Windows update feed](packaging/update-feed.md) for the separate signing procedure.

## Feed configuration

Supply **public** data at compile time. A blank or invalid key set disables the feed. No signing credentials belong here.

| Variable | Purpose |
|---|---|
| `BIRCH_REGISTRY_TRUSTED_KEYS` | Pinned Registry keys for `https://api.birchpad.ru/v2/catalog` |
| `BIRCH_HUB_TRUSTED_KEYS` | Independent keys for `https://api.birchpad.ru/v2/products/birch-hub/updates` |
| `BIRCH_REGISTRY_FALLBACK` | Optional exact signed file in SecurityTrip/birch-registry GitHub Releases |
| `BIRCH_HUB_FALLBACK` | Optional exact signed file in SecurityTrip/birch-hub GitHub Releases |

The checks use the original UTF-8 signed payload, expected product, UTC validity and a per-feed checkpoint. Public Ed25519 keys are standard base64. The cache stores each envelope together with its checkpoint in a single atomic write. The client never accepts expired data for installation. A damaged checkpoint fails closed. Restore a known-good local snapshot before retrying. Reserved network origins, platform, release version, normalized file name, size and SHA-256 are checked independently of presentation data. The package size limit is 1 GiB. Transfers can be cancelled between reads. The current release uses stable packages only.

The profile directory is `%LOCALAPPDATA%/BirchHub/profile` on Windows, `~/Library/Application Support/BirchHub` on macOS and `$XDG_DATA_HOME/birch-hub` (default `~/.local/share/birch-hub`) on Linux. Only known installation locations are inspected. Portable copies in arbitrary folders are not detected. Windows MSI and Linux binaries may lack trusted version information.

## Automatic signature renewal

[GitHub Actions](.github/workflows/renew.yml) checks the live document, API mirror and release assets daily at 05:23 UTC. Once the signature is seven days old or has at most 14 days left, a dedicated locked branch renews it for 30 days from signing and verifies the published bytes. Only the validity window and signatures can change. New versions, withdrawals and key rotation still require manual review.

Use `check` to validate without publishing. The repository owner can run `renew-now` on `renewal-v1` for an early renewal. See the [operations guide in Russian](https://github.com/SecurityTrip/birch-registry/blob/3d5a399c5ef69195b9992fd06016a7c1dcd89a09/docs/renewal.md) for setup and recovery.

## Sources

The Git dependency is pinned in Cargo.toml and Cargo.lock. To experiment with a sibling checkout, change the two package dependencies locally to `../birch-kit/crates/feed` and `../birch-kit/crates/ui` and retain the GPUI feature on the latter. Restore the pinned dependencies and lockfile before CI.

The [Birchpad](https://github.com/SecurityTrip/Birchpad/tree/04d1b1d) icon, layout colors, platform compatibility adapters and update integration are used or adapted under MIT OR Apache-2.0. Copyright (c) 2026 The Birchpad Contributors. See [MIT](LICENSE-MIT) and [Apache-2.0](LICENSE-APACHE).
