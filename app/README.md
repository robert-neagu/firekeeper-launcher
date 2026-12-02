# Firekeeper desktop app

Tauri 2 with a SvelteKit front end. The window calls Rust only through the Tauri commands in [`src-tauri/src/main.rs`](src-tauri/src/main.rs), which run the same code as the `firekeeper` CLI (the `firekeeper-cli` library). The UI holds no logic of its own.

The UI is deliberately plain and unstyled for now: no visual design has been chosen yet. The window icon is a grey placeholder.

## Building

Needs Node 22 and pnpm 10, plus on Linux the WebKitGTK libraries Tauri uses:

```sh
sudo apt-get install libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

```sh
cd app
pnpm install
pnpm check                 # type-check the UI
pnpm tauri dev             # run the app, reloading the UI on changes
pnpm build && cargo build --manifest-path src-tauri/Cargo.toml   # build without running
```

`src-tauri` is a Cargo workspace of its own, so building the CLI, the server and the libraries never needs WebKitGTK. Packaging (AppImage, Flatpak, Windows installer) is step 3.10; `bundle.active` is off until then.

The app uses the same library, settings and backups as the CLI. To try it on test data, start it with `FIREKEEPER_HOME=/tmp/fk pnpm tauri dev`.
