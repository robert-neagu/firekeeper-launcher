//! Gate M2, run automatically: two `firekeeper` homes paired with one real
//! server pass a game back and forth. The server listens on a loopback
//! port (nothing leaves this machine); homes, saves and the server's data
//! are temporary folders, and tokens go to a file in each home, never the
//! OS keychain.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use serde_json::{Value, json};

const PASSWORD: &str = "correct horse battery";

/// A server on a loopback port with its own runtime; stops when dropped.
struct TestServer {
    url: String,
    session: String,
    runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl TestServer {
    fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (url, setup_token) = runtime.block_on(async {
            let options = firekeeper_server::Options {
                insecure_local: true,
                blob_grace: Duration::ZERO,
            };
            let server = firekeeper_server::open_with(data.path(), &options)
                .await
                .unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let router = server.router;
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            (url, server.setup_token.unwrap())
        });
        let mut server = Self {
            url,
            session: String::new(),
            runtime,
            _data: data,
        };
        server.call(
            "POST",
            "setup",
            None,
            json!({ "token": setup_token, "password": PASSWORD }),
        );
        let login = server.call("POST", "owner/login", None, json!({ "password": PASSWORD }));
        server.session = login["session"].as_str().unwrap().to_owned();
        server
    }

    /// Calls the owner API and returns the JSON answer (or `null`).
    fn call(&self, method: &str, path: &str, session: Option<&str>, body: Value) -> Value {
        let url = format!("{}/api/v1/{path}", self.url);
        self.runtime.block_on(async {
            let client = reqwest::Client::new();
            let mut request = match method {
                "POST" => client.post(url).json(&body),
                "DELETE" => client.delete(url),
                _ => client.get(url),
            };
            if let Some(session) = session {
                request = request.bearer_auth(session);
            }
            let response = request.send().await.unwrap();
            assert!(
                response.status().is_success(),
                "{path}: {}",
                response.status()
            );
            response.json().await.unwrap_or(Value::Null)
        })
    }

    /// A new pairing code, as the owner.
    fn code(&self) -> String {
        let body = self.call("POST", "pair/start", Some(&self.session), json!({}));
        body["code"].as_str().unwrap().to_owned()
    }

    /// Revokes the device called `name`, as the owner.
    fn revoke(&self, name: &str) {
        let devices = self.call("GET", "devices", Some(&self.session), Value::Null);
        let list = devices
            .as_array()
            .or_else(|| devices["devices"].as_array())
            .unwrap();
        let id = list
            .iter()
            .find(|d| d["name"] == name)
            .unwrap_or_else(|| panic!("no device {name:?} in {devices}"))["id"]
            .as_str()
            .unwrap()
            .to_owned();
        self.call(
            "DELETE",
            &format!("devices/{id}"),
            Some(&self.session),
            Value::Null,
        );
    }
}

struct Device {
    home: PathBuf,
}

impl Device {
    fn new(dir: &Path, name: &str) -> Self {
        let home = dir.join(name);
        fs::create_dir_all(&home).unwrap();
        Self { home }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_firekeeper"))
            .args(args)
            .env("FIREKEEPER_HOME", &self.home)
            .env("FIREKEEPER_TOKEN_FILE", self.home.join("tokens.json"))
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "firekeeper {args:?} failed\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(!out.status.success(), "firekeeper {args:?} should fail");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn after<'a>(text: &'a str, marker: &str) -> &'a str {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("{marker:?} not in:\n{text}"));
    text[start + marker.len()..].lines().next().unwrap()
}

fn version_id(backup_output: &str) -> String {
    after(backup_output, "Backed up as version ")
        .trim_end_matches('.')
        .to_owned()
}

#[test]
fn two_paired_devices_pass_a_game_back_and_forth() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let laptop = Device::new(dir.path(), "laptop");

    // Pairing: a dry run uses nothing, then each device pairs with its own code.
    let code = server.code();
    let dry = pc.ok(&["pair", &server.url, &code, "--name", "pc", "--dry-run"]);
    assert!(
        dry.contains("is reachable") && dry.contains("Dry run"),
        "{dry}"
    );
    assert!(!pc.home.join("config.toml").exists());
    assert!(!pc.home.join("tokens.json").exists());
    let paired = pc.ok(&["pair", &server.url, &code, "--name", "pc"]);
    assert!(paired.contains("Paired as \"pc\""), "{paired}");
    let config = read(&pc.home.join("config.toml"));
    assert!(config.contains("backend = \"server\""), "{config}");
    assert!(config.contains(&server.url), "{config}");
    // A pairing code works once.
    let reused = laptop.fails(&["pair", &server.url, &code, "--name", "laptop"]);
    assert!(reused.contains("pairing with"), "{reused}");
    laptop.ok(&["pair", &server.url, &server.code(), "--name", "laptop"]);

    // The same game on both, installed in different folders.
    let (root_pc, root_laptop) = (dir.path().join("root-pc"), dir.path().join("root-laptop"));
    let (saves_pc, saves_laptop) = (root_pc.join("saves"), root_laptop.join("saves"));
    write(&saves_pc.join("slot.sav"), "pc 1");
    write(&saves_pc.join("profile").join("options.ini"), "volume 5");
    fs::create_dir_all(&saves_laptop).unwrap();
    let added = pc.ok(&["game", "add", "Shared", "--root", root_pc.to_str().unwrap()]);
    let id = after(&added, "(").split(')').next().unwrap().to_owned();
    laptop.ok(&[
        "game",
        "add",
        "Shared",
        "--id",
        &id,
        "--root",
        root_laptop.to_str().unwrap(),
    ]);
    pc.ok(&["saves", "set", "Shared", saves_pc.to_str().unwrap()]);
    laptop.ok(&["saves", "set", "Shared", saves_laptop.to_str().unwrap()]);

    // PC backs up; the laptop restores it.
    let v1 = version_id(&pc.ok(&["backup", "Shared"]));
    laptop.ok(&["restore", "Shared", "--yes"]);
    assert_eq!(read(&saves_laptop.join("slot.sav")), "pc 1");
    assert_eq!(
        read(&saves_laptop.join("profile").join("options.ini")),
        "volume 5"
    );

    // The laptop plays on and backs up.
    write(&saves_laptop.join("slot.sav"), "laptop 2");
    let v2 = version_id(&laptop.ok(&["backup", "Shared"]));

    // The PC has also changed its files: its backup is refused, because the
    // server has a newer version it never synced.
    write(&saves_pc.join("slot.sav"), "pc 2, never backed up");
    let refused = pc.fails(&["backup", "Shared"]);
    assert!(
        refused.contains("newer than what this device last synced"),
        "{refused}"
    );

    // The PC restores the laptop's version (keeping its own file in recovery).
    let restored = pc.ok(&["restore", "Shared", "--yes"]);
    assert_eq!(read(&saves_pc.join("slot.sav")), "laptop 2");
    assert!(restored.contains("firekeeper undo"), "{restored}");

    // History: the same two versions on both, each marked by who made it.
    let history = pc.ok(&["history", "Shared"]);
    let line = |v: &str| {
        history
            .lines()
            .find(|l| l.starts_with(v))
            .unwrap()
            .to_owned()
    };
    assert!(line(&v1).contains("this device"), "{history}");
    assert!(!line(&v2).contains("this device"), "{history}");
    assert!(line(&v2).contains("latest"), "{history}");

    // And the PC can back up again on top.
    write(&saves_pc.join("slot.sav"), "pc 3");
    let v3 = version_id(&pc.ok(&["backup", "Shared"]));
    laptop.ok(&["restore", "Shared", "--yes"]);
    assert_eq!(read(&saves_laptop.join("slot.sav")), "pc 3");
    assert!(laptop.ok(&["history", "Shared"]).contains(&v3));
}

#[test]
fn a_revoked_device_is_told_to_pair_again() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    pc.ok(&["pair", &server.url, &server.code(), "--name", "pc"]);
    let saves = dir.path().join("saves");
    write(&saves.join("slot.sav"), "1");
    pc.ok(&["game", "add", "Solo"]);
    pc.ok(&["saves", "set", "Solo", saves.to_str().unwrap()]);
    pc.ok(&["backup", "Solo"]);

    server.revoke("pc");
    write(&saves.join("slot.sav"), "2");
    let err = pc.fails(&["backup", "Solo"]);
    assert!(err.contains("no longer paired"), "{err}");
    assert!(err.contains("firekeeper pair"), "{err}");
}

#[test]
fn an_unpaired_server_backend_explains_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    fs::write(
        pc.home.join("config.toml"),
        "[storage]\nbackend = \"server\"\nurl = \"http://127.0.0.1:9\"\n",
    )
    .unwrap();
    let saves = dir.path().join("saves");
    write(&saves.join("slot.sav"), "1");
    pc.ok(&["game", "add", "Solo"]);
    pc.ok(&["saves", "set", "Solo", saves.to_str().unwrap()]);
    let err = pc.fails(&["backup", "Solo"]);
    assert!(err.contains("not paired with http://127.0.0.1:9"), "{err}");
}

#[test]
fn pairing_leaves_an_existing_storage_section_alone() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    let mine = "# my settings\n[storage]\nbackend = \"local\"\n";
    fs::write(pc.home.join("config.toml"), mine).unwrap();
    let out = pc.ok(&["pair", &server.url, &server.code(), "--name", "pc"]);
    assert!(out.contains("left as it is"), "{out}");
    assert!(out.contains("backend = \"server\""), "{out}");
    assert_eq!(read(&pc.home.join("config.toml")), mine);

    // A file without [storage] gets one appended, keeping what was there.
    let laptop = Device::new(dir.path(), "laptop");
    let other = "# keep me\n[retention]\nkeep_last = 5\n";
    fs::write(laptop.home.join("config.toml"), other).unwrap();
    laptop.ok(&["pair", &server.url, &server.code(), "--name", "laptop"]);
    let config = read(&laptop.home.join("config.toml"));
    assert!(config.starts_with(other), "{config}");
    assert!(config.contains("backend = \"server\""), "{config}");
}

#[test]
fn a_token_file_replaces_the_keychain_and_says_so() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let deck = Device::new(dir.path(), "deck");
    let token_file = dir.path().join("deck-secrets").join("token.json");
    let token_arg = token_file.to_str().unwrap();

    let out = deck.run(&[
        "pair",
        &server.url,
        &server.code(),
        "--name",
        "deck",
        "--token-file",
        token_arg,
    ]);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains(&format!("token is in {token_arg}")),
        "{stdout}"
    );
    assert!(stderr.contains("not in the OS keychain"), "{stderr}");
    // The token went to the chosen file, not the test hook's file.
    assert!(read(&token_file).contains(&server.url));
    assert!(!deck.home.join("tokens.json").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&token_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let config = read(&deck.home.join("config.toml"));
    assert!(config.contains("token_file = "), "{config}");

    // Later commands read it from there, and say so each time.
    let saves = dir.path().join("saves");
    write(&saves.join("slot.sav"), "1");
    deck.ok(&["game", "add", "Solo"]);
    deck.ok(&["saves", "set", "Solo", saves.to_str().unwrap()]);
    let out = deck.run(&["backup", "Solo"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("[storage] token_file"));
}

#[test]
fn a_relative_token_file_in_config_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    fs::write(
        pc.home.join("config.toml"),
        "[storage]\nbackend = \"server\"\nurl = \"http://127.0.0.1:9\"\ntoken_file = \"token.json\"\n",
    )
    .unwrap();
    let saves = dir.path().join("saves");
    write(&saves.join("slot.sav"), "1");
    pc.ok(&["game", "add", "Solo"]);
    pc.ok(&["saves", "set", "Solo", saves.to_str().unwrap()]);
    let err = pc.fails(&["backup", "Solo"]);
    assert!(err.contains("must be an absolute path"), "{err}");
}

#[test]
fn pairing_over_plain_http_to_another_host_needs_insecure() {
    let dir = tempfile::tempdir().unwrap();
    let pc = Device::new(dir.path(), "pc");
    // Refused before anything is sent: 192.0.2.0/24 is a documentation
    // range, and nothing is contacted.
    let err = pc.fails(&["pair", "http://192.0.2.1:8080", "123456", "--dry-run"]);
    assert!(err.contains("plain http://"), "{err}");
    assert!(err.contains("--insecure"), "{err}");
    assert!(!pc.home.join("config.toml").exists());
}

/// Not a real test: the fake game for `launch` (see `tests/launch.rs`).
#[test]
fn game_process() {
    let Ok(save) = std::env::var("FK_GAME_SAVE") else {
        return;
    };
    let seen = std::env::var("FK_GAME_SEEN").unwrap();
    fs::write(
        seen,
        fs::read_to_string(&save).unwrap_or_else(|_| "<none>".into()),
    )
    .unwrap();
    fs::write(&save, std::env::var("FK_GAME_WRITE").unwrap()).unwrap();
    std::process::exit(0);
}

#[test]
fn launch_syncs_through_the_server() {
    let server = TestServer::start();
    let dir = tempfile::tempdir().unwrap();
    let exe = std::env::current_exe().unwrap();
    let devices = [
        Device::new(dir.path(), "pc"),
        Device::new(dir.path(), "laptop"),
    ];
    let mut id: Option<String> = None;
    for (n, device) in devices.iter().enumerate() {
        let name = if n == 0 { "pc" } else { "laptop" };
        device.ok(&["pair", &server.url, &server.code(), "--name", name]);
        let root = dir.path().join(format!("{name}-install"));
        fs::create_dir_all(root.join("saves")).unwrap();
        let mut args = vec![
            "game",
            "add",
            "Lantern",
            "--exe",
            exe.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
        ];
        let shared: String = id.clone().unwrap_or_default();
        if !shared.is_empty() {
            args.extend(["--id", shared.as_str()]);
        }
        let added = device.ok(&args);
        id.get_or_insert_with(|| after(&added, "(").split(')').next().unwrap().to_owned());
        device.ok(&[
            "saves",
            "set",
            "Lantern",
            root.join("saves").to_str().unwrap(),
        ]);
    }
    let launch = |device: &Device, name: &str, text: &str| -> (String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_firekeeper"))
            .args([
                "launch",
                "Lantern",
                "--",
                "game_process",
                "--exact",
                "--test-threads=1",
                "--nocapture",
                "-q",
            ])
            .env("FIREKEEPER_HOME", &device.home)
            .env("FIREKEEPER_TOKEN_FILE", device.home.join("tokens.json"))
            .env(
                "FK_GAME_SAVE",
                dir.path().join(format!("{name}-install/saves/slot.sav")),
            )
            .env("FK_GAME_SEEN", dir.path().join(format!("{name}-seen.txt")))
            .env("FK_GAME_WRITE", text)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(stdout.contains("Backed up as version"), "{stdout}");
        (
            read(&dir.path().join(format!("{name}-seen.txt"))),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (seen, stderr) = launch(&devices[0], "pc", "pc 1");
    assert_eq!(seen, "<none>");
    assert!(!stderr.contains("Warning"), "{stderr}");
    assert_eq!(launch(&devices[1], "laptop", "laptop 2").0, "pc 1");

    // The laptop says it is playing (or crashed while playing): the PC is
    // warned but still plays, and releases its own lock afterwards.
    let tokens: Value = serde_json::from_str(&read(&devices[1].home.join("tokens.json"))).unwrap();
    let laptop_token = tokens[&server.url].as_str().unwrap();
    let game = id.unwrap();
    let lock = server.call(
        "POST",
        &format!("games/{game}/lock"),
        Some(laptop_token),
        json!({}),
    );
    assert!(lock["other"].is_null(), "{lock}");
    let (seen, stderr) = launch(&devices[0], "pc", "pc 3");
    assert_eq!(seen, "laptop 2");
    assert!(stderr.contains("Warning: \"laptop\" started"), "{stderr}");
    let lock = server.call(
        "POST",
        &format!("games/{game}/lock"),
        Some(laptop_token),
        json!({}),
    );
    assert!(lock["other"].is_null(), "the PC kept its lock: {lock}");
}
