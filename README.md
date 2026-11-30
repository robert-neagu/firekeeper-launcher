# Firekeeper Launcher

An open-source, self-hostable game launcher that gives any game Steam-style cloud saves on a server you own.

Firekeeper targets the games no store syncs for you: DRM-free and old PC copies, recompilations and source ports released on GitHub or GitLab, and emulated games.

> **Work in progress.** Firekeeper is in early development and is not usable yet. See [`docs/design.md`](docs/design.md) for the design.

## Planned for v1

- One library for native games, emulated games and apps installed from GitHub or GitLab releases.
- Automatic save sync: download before launch, upload after exit, every upload kept as a version.
- Save locations found automatically for known games, or chosen by hand.
- A self-hosted server in one Docker container, with each PC paired by a code.
- Linux (including Steam Deck) and Windows.

## Building

Requires stable Rust (1.85 or newer).

```sh
cargo build --workspace
cargo test --workspace
```

## Credits

- [Ludusavi Manifest](https://github.com/mtkennerly/ludusavi-manifest): save location data, downloaded at runtime and never bundled.
- [PCGamingWiki](https://www.pcgamingwiki.com/): the source of the manifest's data, licensed CC BY-NC-SA 3.0.

## Licence

MIT. See [LICENSE](LICENSE).
