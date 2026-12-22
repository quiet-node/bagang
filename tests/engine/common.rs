//! Helpers shared by the tests that run the built `bagang` program.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};

/// A home folder and a data folder of their own, with `settings.json` naming `port`.
pub struct Folders {
    pub home: tempfile::TempDir,
    pub data: PathBuf,
    _data_root: tempfile::TempDir,
}

impl Folders {
    /// A data folder that only the owner's account can open, with port 0 in `settings.json`.
    pub fn new() -> Self {
        Self::with_port(0)
    }

    pub fn with_port(port: u16) -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        fs::DirBuilder::new().mode(0o700).create(&data).unwrap();
        fs::write(data.join("settings.json"), format!(r#"{{"port": {port}}}"#)).unwrap();
        Self {
            home: tempfile::tempdir().unwrap(),
            data,
            _data_root: root,
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.data.join("owner.sock")
    }

    /// The `bagang` program with this home folder and data folder, and nothing else from the environment that names them.
    pub fn command(&self, args: &[&str]) -> Command {
        command(self.home.path(), Some(&self.data), args)
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

/// The `bagang` program with only the given home folder and `BAGANG_DATA_DIR`.
pub fn command(home: &Path, data_dir: Option<&Path>, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bagang"));
    command
        .args(args)
        .env("HOME", home)
        .env_remove("BAGANG_DATA_DIR")
        .env_remove("BAGANG_API_KEY")
        .stdin(Stdio::null());
    if let Some(dir) = data_dir {
        command.env("BAGANG_DATA_DIR", dir);
    }
    command
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A running `bagang serve`. Dropping it stops the server with SIGTERM and waits for it.
pub struct Server {
    child: Option<Child>,
    /// The first line the server wrote, which reports its address.
    line: String,
    stdout: BufReader<ChildStdout>,
    /// The address the server reports it bound, such as `127.0.0.1:53211`.
    pub address: String,
}

impl Server {
    /// Starts `bagang serve` and waits for the line that reports the address it bound.
    pub fn start(folders: &Folders) -> Self {
        Self::spawn(folders.command(&["serve"]))
    }

    /// Runs `serve`, a `bagang serve` command, and waits for the line that reports the address it bound.
    pub fn spawn(mut serve: Command) -> Self {
        let mut child = serve
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let Some(address) = line
            .trim_end()
            .strip_prefix("listening on ")
            .and_then(|rest| rest.split_whitespace().next())
        else {
            let output = child.wait_with_output().unwrap();
            panic!(
                "the server did not report its address: {line:?} {}",
                stderr(&output)
            );
        };
        Self {
            address: address.to_owned(),
            child: Some(child),
            line,
            stdout,
        }
    }

    pub fn port(&self) -> u16 {
        self.address.rsplit(':').next().unwrap().parse().unwrap()
    }

    /// Stops the server with SIGTERM, a deliberate stop, and returns how it exited.
    pub fn stop(mut self) -> ExitStatus {
        stop(self.child.as_mut().unwrap())
    }

    /// Stops the server and returns everything it wrote to its standard output and its standard error.
    pub fn stop_and_read(mut self) -> String {
        let child = self.child.as_mut().unwrap();
        stop(child);
        let mut printed = std::mem::take(&mut self.line);
        self.stdout.read_to_string(&mut printed).unwrap();
        let mut stderr = child.stderr.take().unwrap();
        stderr.read_to_string(&mut printed).unwrap();
        printed
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child
            && child.try_wait().ok().flatten().is_none()
        {
            stop(child);
        }
    }
}

fn stop(child: &mut Child) -> ExitStatus {
    let status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    child.wait().unwrap()
}

/// An HTTP response: its status code and its body.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// Sends `request`, raw bytes ending the head with an empty line, and reads the whole response. The request should carry `Connection: close`.
pub fn exchange(mut stream: impl Read + Write, request: &str) -> Response {
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    Response {
        status,
        body: body.to_owned(),
    }
}

/// Sends `request` to the HTTP port at `address`.
pub fn http(address: &str, request: &str) -> Response {
    exchange(std::net::TcpStream::connect(address).unwrap(), request)
}

/// Sends `request` over the owner socket.
pub fn owner(socket: &Path, request: &str) -> Response {
    exchange(UnixStream::connect(socket).unwrap(), request)
}

/// A `POST` with a JSON body of `{}` and the given extra header lines, each ending in `\r\n`.
pub fn post(path: &str, headers: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\n{headers}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    )
}

/// The program's own version, which the tool states in `Bagang-Version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The command that restarts the service the install script registers on this system.
pub const RESTART: &str = if cfg!(target_os = "macos") {
    "launchctl kickstart -k gui/$(id -u)/com.github.quiet-node.bagang"
} else {
    "systemctl --user restart bagang.service"
};

/// The command that starts the service the install script registers on this system.
pub const START: &str = if cfg!(target_os = "macos") {
    "launchctl kickstart gui/$(id -u)/com.github.quiet-node.bagang"
} else {
    "systemctl --user start bagang.service"
};

/// The permission bits of `path`.
pub fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

pub fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes the running server's port to `settings.json`, so the command-line tool finds it. The server read the file once, at its start.
pub fn point_at(folders: &Folders, server: &Server) {
    fs::write(
        folders.data.join("settings.json"),
        format!(r#"{{"port": {}}}"#, server.port()),
    )
    .unwrap();
}

/// Every log file of the data folder, joined.
pub fn logs(folders: &Folders) -> String {
    let mut text = String::new();
    for entry in fs::read_dir(folders.data.join("logs")).unwrap() {
        text.push_str(&fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    text
}

/// Creates a key of `kind` named `name` with `bagang key create` against the running server, and returns the key.
pub fn create_key(folders: &Folders, name: &str, kind: &str) -> String {
    let output = folders.run(&["key", "create", name, "--kind", kind]);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    answer["data"]["key"].as_str().unwrap().to_owned()
}

/// Checks `ready` every 20 ms for up to 10 seconds, and returns whether it became true.
pub fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    for _ in 0..500 {
        if ready() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// Runs `bagang status` against the running server and returns the answer's `data`.
pub fn status(folders: &Folders) -> serde_json::Value {
    let output = folders.run(&["status"]);
    assert!(output.status.success(), "{output:?}");
    let answer: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    answer["data"].clone()
}

/// The newest schema version: the upgrade steps are `src/storage/upgrade/1.sql` to `<n>.sql`, with no gap.
pub fn newest_schema_version() -> u32 {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/storage/upgrade");
    let steps = fs::read_dir(folder)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "sql")
        })
        .count();
    u32::try_from(steps).unwrap()
}
