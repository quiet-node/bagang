//! Tests of `install.sh`: each run uses a temporary home folder, a fixture release read through `file://` URLs, and stub service tools on `PATH`, so no test reaches the network, the owner's real service manager, or a real data folder.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const VERSION: &str = "v9.9.9";
const OLDER: &str = "v9.9.8";
const LABEL: &str = "com.github.quiet-node.bagang";

/// One temporary machine: a home folder, a fixture release, stub tools, and a log of the stub calls.
struct Machine {
    root: tempfile::TempDir,
    os: &'static str,
    arch: &'static str,
}

impl Machine {
    fn new(os: &'static str, arch: &'static str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let m = Machine { root, os, arch };
        fs::create_dir_all(m.home()).unwrap();
        fs::create_dir_all(m.stubs()).unwrap();
        fs::create_dir_all(m.release()).unwrap();
        m.write_stubs();
        m.publish(OLDER);
        m.publish(VERSION);
        m.set_newest(VERSION);
        m
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn stubs(&self) -> PathBuf {
        self.root.path().join("stubs")
    }

    fn release(&self) -> PathBuf {
        self.root.path().join("release")
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls.log")).unwrap_or_default()
    }

    fn installed(&self) -> PathBuf {
        self.home().join(".local/bin/bagang")
    }

    fn plist(&self) -> PathBuf {
        self.home()
            .join(format!("Library/LaunchAgents/{LABEL}.plist"))
    }

    fn unit(&self) -> PathBuf {
        self.home().join(".config/systemd/user/bagang.service")
    }

    fn target(&self) -> &'static str {
        match self.os {
            "Darwin" => "aarch64-apple-darwin",
            _ => match self.arch {
                "aarch64" | "arm64" => "aarch64-unknown-linux-gnu",
                _ => "x86_64-unknown-linux-gnu",
            },
        }
    }

    /// Writes a stub that logs its name and arguments, then runs `body`.
    fn stub(&self, name: &str, body: &str) {
        let path = self.stubs().join(name);
        let log = self.root.path().join("calls.log");
        fs::write(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"{name} $*\" >> '{}'\n{body}\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn write_stubs(&self) {
        let os = self.os;
        let arch = self.arch;
        self.stub(
            "uname",
            &format!("case \"$1\" in -s) echo {os} ;; -m) echo {arch} ;; *) echo {os} ;; esac"),
        );
        self.stub("sysctl", "echo 0");
        self.stub(
            "launchctl",
            "case \"$1\" in print) exit 113 ;; esac; exit 0",
        );
        self.stub(
            "systemctl",
            "case \"$*\" in *is-active*) exit 3 ;; esac; exit 0",
        );
        self.stub("loginctl", "exit 0");
        self.stub("sudo", "exit 1");
        self.stub("sleep", "exit 0");
    }

    /// Puts an archive for every target and its checksum file into the fixture release of `version`.
    fn publish(&self, version: &str) {
        let dir = self.release().join(version);
        fs::create_dir_all(&dir).unwrap();
        for target in [
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ] {
            let name = format!("bagang-{version}-{target}");
            let staging = self.root.path().join("staging").join(&name);
            fs::create_dir_all(&staging).unwrap();
            let program = staging.join("bagang");
            // `status` fails while `$HOME/status-fails` holds a count above 0, one fewer each time, as a server that is still starting does.
            fs::write(
                &program,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = status ]; then n=$(cat \"$HOME/status-fails\" 2>/dev/null || echo 0); if [ \"$n\" -gt 0 ]; then echo $((n - 1)) > \"$HOME/status-fails\"; exit 3; fi; fi\necho 'bagang {version}'\n"
                ),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            let archive = dir.join(format!("{name}.tar.gz"));
            let status = Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(staging.parent().unwrap())
                .arg(&name)
                .env("COPYFILE_DISABLE", "1")
                .status()
                .unwrap();
            assert!(status.success());
            let sum = sha256(&archive);
            fs::write(
                dir.join(format!("{name}.tar.gz.sha256")),
                format!("{sum}  {name}.tar.gz\n"),
            )
            .unwrap();
        }
    }

    fn set_newest(&self, version: &str) {
        fs::write(
            self.release().join("releases.json"),
            format!(
                "[{{\"url\":\"x\",\"tag_name\":\"{version}\",\"prerelease\":true,\"assets\":[]}},{{\"tag_name\":\"{OLDER}\"}}]"
            ),
        )
        .unwrap();
    }

    fn checksum_file(&self, version: &str) -> PathBuf {
        self.release()
            .join(version)
            .join(format!("bagang-{version}-{}.tar.gz.sha256", self.target()))
    }

    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.stubs().display());
        Command::new("/bin/sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path)
            .env(
                "BAGANG_INSTALL_BASE_URL",
                format!("file://{}", self.release().display()),
            )
            .env(
                "BAGANG_INSTALL_API_URL",
                format!("file://{}/releases.json", self.release().display()),
            )
            .output()
            .unwrap()
    }
}

fn sha256(path: &Path) -> String {
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg("if command -v sha256sum >/dev/null 2>&1; then sha256sum \"$1\"; else shasum -a 256 \"$1\"; fi")
        .arg("sh")
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Nothing is installed and no service tool is called.
fn assert_nothing_installed(m: &Machine) {
    assert!(!m.installed().exists(), "the program was installed");
    assert!(!m.plist().exists(), "the launch agent was written");
    assert!(!m.unit().exists(), "the unit was written");
    let calls = m.calls();
    assert!(!calls.contains("launchctl"), "{calls}");
    assert!(!calls.contains("systemctl"), "{calls}");
}

#[test]
fn a_checksum_that_does_not_match_refuses_before_installing() {
    let m = Machine::new("Linux", "x86_64");
    fs::write(
        m.checksum_file(VERSION),
        format!(
            "{}  bagang-{VERSION}-{}.tar.gz\n",
            "0".repeat(64),
            m.target()
        ),
    )
    .unwrap();
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("checksum"), "{}", text(&out));
    assert_nothing_installed(&m);
}

#[test]
fn an_empty_checksum_file_refuses() {
    let m = Machine::new("Darwin", "arm64");
    fs::write(m.checksum_file(VERSION), "").unwrap();
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("checksum"), "{}", text(&out));
    assert_nothing_installed(&m);
}

#[test]
fn a_missing_checksum_file_refuses() {
    let m = Machine::new("Darwin", "arm64");
    fs::remove_file(m.checksum_file(VERSION)).unwrap();
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert_nothing_installed(&m);
}

#[test]
fn a_checksum_file_for_another_archive_refuses() {
    let m = Machine::new("Linux", "x86_64");
    let other = m.release().join(VERSION).join(format!(
        "bagang-{VERSION}-aarch64-unknown-linux-gnu.tar.gz.sha256"
    ));
    fs::copy(other, m.checksum_file(VERSION)).unwrap();
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert_nothing_installed(&m);
}

#[test]
fn root_is_refused() {
    let m = Machine::new("Linux", "x86_64");
    m.stub("id", "echo 0");
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("root"), "{}", text(&out));
    assert_nothing_installed(&m);
}

#[test]
fn mac_install_is_owned_by_the_user_and_registers_a_launch_agent() {
    let m = Machine::new("Darwin", "arm64");
    let out = m.run(&[]);
    assert!(out.status.success(), "{}", text(&out));

    let meta = fs::metadata(m.installed()).unwrap();
    assert_eq!(meta.uid(), fs::metadata(m.home()).unwrap().uid());
    assert_eq!(meta.permissions().mode() & 0o777, 0o755);
    let ran = Command::new(m.installed()).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim(),
        format!("bagang {VERSION}")
    );

    let plist = fs::read_to_string(m.plist()).unwrap();
    assert!(
        plist.contains(&format!("<string>{LABEL}</string>")),
        "{plist}"
    );
    assert!(
        plist.contains(&format!("<string>{}</string>", m.installed().display())),
        "{plist}"
    );
    assert!(plist.contains("<string>serve</string>"), "{plist}");
    assert!(plist.contains("<key>SuccessfulExit</key>"), "{plist}");
    assert!(plist.contains("<key>RunAtLoad</key>"), "{plist}");

    let calls = m.calls();
    assert!(calls.contains("launchctl bootstrap gui/"), "{calls}");
    assert!(calls.contains(&m.plist().display().to_string()), "{calls}");
    assert!(!calls.contains("sudo"), "{calls}");
    assert!(!calls.contains("systemctl"), "{calls}");
}

#[test]
fn linux_install_registers_a_user_unit_with_a_restart_delay() {
    let m = Machine::new("Linux", "aarch64");
    let out = m.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let ran = Command::new(m.installed()).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim(),
        format!("bagang {VERSION}")
    );

    let unit = fs::read_to_string(m.unit()).unwrap();
    assert!(
        unit.contains("ExecStart=\"%h/.local/bin/bagang\" serve"),
        "{unit}"
    );
    assert!(unit.contains("Restart=on-failure"), "{unit}");
    assert!(unit.contains("RestartSec=10"), "{unit}");
    assert!(unit.contains("WantedBy=default.target"), "{unit}");

    let calls = m.calls();
    assert!(calls.contains("systemctl --user daemon-reload"), "{calls}");
    assert!(
        calls.contains("systemctl --user enable --now bagang.service"),
        "{calls}"
    );
    assert!(!calls.contains("sudo"), "{calls}");
    assert!(!calls.contains("launchctl"), "{calls}");
    assert!(
        text(&out).contains("loginctl enable-linger"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_second_run_upgrades_and_leaves_a_running_linux_server_alone() {
    let m = Machine::new("Linux", "x86_64");
    assert!(m.run(&[OLDER]).status.success());
    m.stub(
        "systemctl",
        "case \"$*\" in *is-active*) exit 0 ;; esac; exit 0",
    );
    let out = m.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let ran = Command::new(m.installed()).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim(),
        format!("bagang {VERSION}")
    );
    let calls = m.calls();
    let second = calls.rsplit("is-active").next().unwrap();
    assert!(!second.contains("enable --now"), "{calls}");
    assert!(!second.contains("restart"), "{calls}");
    assert!(
        text(&out).contains("systemctl --user restart bagang.service"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_second_run_upgrades_and_leaves_a_running_mac_server_alone() {
    let m = Machine::new("Darwin", "arm64");
    assert!(m.run(&[OLDER]).status.success());
    m.stub("launchctl", "exit 0");
    let out = m.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let ran = Command::new(m.installed()).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim(),
        format!("bagang {VERSION}")
    );
    let calls = m.calls();
    let second = calls.rsplit("launchctl print").next().unwrap();
    assert!(!second.contains("bootstrap"), "{calls}");
    assert!(!second.contains("kickstart"), "{calls}");
    assert!(
        text(&out).contains("launchctl kickstart -k gui/"),
        "{}",
        text(&out)
    );
}

#[test]
fn a_version_argument_installs_that_version() {
    let m = Machine::new("Linux", "x86_64");
    let out = m.run(&["9.9.8"]);
    assert!(out.status.success(), "{}", text(&out));
    let ran = Command::new(m.installed()).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout).trim(),
        format!("bagang {OLDER}")
    );
}

#[test]
fn a_malformed_version_is_refused() {
    let m = Machine::new("Linux", "x86_64");
    for bad in ["../v9.9.9", "v9.9", "latest", "v9.9.9-rc1"] {
        let out = m.run(&[bad]);
        assert!(!out.status.success(), "{bad}");
        assert_nothing_installed(&m);
    }
}

#[test]
fn a_malformed_newest_release_is_refused() {
    let m = Machine::new("Linux", "x86_64");
    m.set_newest("v9.9.9/../../x");
    let out = m.run(&[]);
    assert!(!out.status.success());
    assert_nothing_installed(&m);
}

#[test]
fn an_unsupported_machine_is_refused() {
    for (os, arch) in [
        ("Darwin", "x86_64"),
        ("FreeBSD", "amd64"),
        ("Linux", "riscv64"),
    ] {
        let m = Machine::new(os, arch);
        let out = m.run(&[]);
        assert!(!out.status.success(), "{os} {arch}");
        assert!(text(&out).contains("not supported"), "{}", text(&out));
        assert_nothing_installed(&m);
    }
}

#[test]
fn an_apple_silicon_shell_under_rosetta_gets_the_apple_silicon_build() {
    let m = Machine::new("Darwin", "x86_64");
    m.stub("sysctl", "echo 1");
    let out = m.run(&[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(m.installed().exists());
}

#[test]
fn no_data_folder_is_created() {
    for (os, arch) in [("Darwin", "arm64"), ("Linux", "x86_64")] {
        let m = Machine::new(os, arch);
        assert!(m.run(&[]).status.success());
        assert!(!m.home().join("Library/Application Support/bagang").exists());
        assert!(!m.home().join(".local/share/bagang").exists());
    }
}

#[test]
fn a_new_server_is_waited_for_until_it_answers() {
    for (os, arch) in [("Darwin", "arm64"), ("Linux", "x86_64")] {
        let m = Machine::new(os, arch);
        fs::write(m.home().join("status-fails"), "3").unwrap();
        let out = m.run(&[]);
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(m.calls().matches("sleep 1").count(), 3, "{}", m.calls());
        assert!(
            text(&out).contains("the server is started"),
            "{}",
            text(&out)
        );
    }
}

#[test]
fn a_new_server_that_never_answers_fails_and_names_its_log() {
    for (os, arch, log) in [
        ("Darwin", "arm64", "Library/Logs/bagang.log"),
        ("Linux", "x86_64", "journalctl --user -u bagang.service"),
    ] {
        let m = Machine::new(os, arch);
        fs::write(m.home().join("status-fails"), "100").unwrap();
        let out = m.run(&[]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(text(&out).contains(log), "{}", text(&out));
        assert!(
            !text(&out).contains("the server is started"),
            "{}",
            text(&out)
        );
        assert_eq!(m.calls().matches("sleep 1").count(), 10, "{}", m.calls());
    }
}
