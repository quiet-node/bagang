#!/bin/sh
# Installs or upgrades Bagang for the current user, with no administrator rights.
#
#   curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh -s -- v0.0.1
#
# With no argument it installs the newest release; with a version it installs that one.
# It downloads the archive for this machine and its .sha256 file, refuses to install when
# the checksum does not match, installs the program as ~/.local/bin/bagang, and registers
# the service: a launch agent on macOS, a systemd user unit on Linux. Running it again is
# the upgrade: it replaces the program and leaves a running server alone, printing the
# command that restarts it. It never creates or touches the data folder.
#
# To remove Bagang, see the README's install section. The data folder is left in place.

set -eu

REPO="quiet-node/bagang"
LABEL="com.github.quiet-node.bagang"

say() {
    printf 'bagang install: %s\n' "$*"
}

fail() {
    printf 'bagang install: error: %s\n' "$*" >&2
    exit 1
}

fetch() {
    curl -fsSL --proto-redir '=https' "$1"
}

# Prints the release target of this machine, or fails.
detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os" in
        Darwin)
            # A shell under Rosetta reports x86_64 on Apple Silicon.
            if [ "$arch" = "arm64" ] || [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = "1" ]; then
                echo "aarch64-apple-darwin"
            else
                fail "macOS on $arch is not supported: Bagang is built for Apple Silicon only."
            fi
            ;;
        Linux)
            case "$arch" in
                x86_64 | amd64) echo "x86_64-unknown-linux-gnu" ;;
                aarch64 | arm64) echo "aarch64-unknown-linux-gnu" ;;
                *) fail "Linux on $arch is not supported: Bagang is built for x86_64 and arm64." ;;
            esac
            ;;
        *) fail "$os is not supported: Bagang runs on macOS (Apple Silicon) and Linux." ;;
    esac
}

# Prints the version as vMAJOR.MINOR.PATCH, or fails.
check_version() {
    case "$1" in
        v*) v="$1" ;;
        *) v="v$1" ;;
    esac
    if printf '%s\n' "$v" | grep -Eqx 'v[0-9]+\.[0-9]+\.[0-9]+'; then
        echo "$v"
    else
        fail "'$1' is not a version such as v0.0.1."
    fi
}

# Prints the tag of the newest release. GitHub's latest release skips pre-releases, so the
# list of releases, newest first, is read instead (ADR-0022 decision 7).
newest_version() {
    api="${BAGANG_INSTALL_API_URL:-https://api.github.com/repos/$REPO/releases?per_page=1}"
    list="$(fetch "$api")" || fail "could not read the list of releases."
    tag="$(printf '%s\n' "$list" | tr ',{}' '\n\n\n' | sed -n 's/^ *"tag_name" *: *"\([^"]*\)" *$/\1/p' | head -n 1)"
    [ -n "$tag" ] || fail "the list of releases names no release."
    check_version "$tag"
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        fail "neither sha256sum nor shasum is installed, so the download cannot be checked."
    fi
}

xml_escape() {
    printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}

# Waits up to 10 seconds for a newly started server to answer `bagang status`; fails with where its log is.
wait_for_server() {
    tries=0
    until "$1" status >/dev/null 2>&1; do
        tries=$((tries + 1))
        [ "$tries" -le 10 ] || fail "the server did not answer within 10 seconds. Its log: $2"
        sleep 1
    done
    say "the server is started and starts again at each login."
}

register_mac() {
    bin="$1"
    uid="$(id -u)"
    agents="$HOME/Library/LaunchAgents"
    plist="$agents/$LABEL.plist"
    mkdir -p "$agents" "$HOME/Library/Logs"
    log="$(xml_escape "$HOME/Library/Logs/bagang.log")"
    cat > "$plist.tmp" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$(xml_escape "$bin")</string>
        <string>serve</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>$log</string>
    <key>StandardErrorPath</key>
    <string>$log</string>
</dict>
</plist>
EOF
    mv -f "$plist.tmp" "$plist"
    if launchctl print "gui/$uid/$LABEL" >/dev/null 2>&1; then
        say "the server was already running, and keeps the program it started with. Restart it to use the new one:"
        say "  launchctl kickstart -k gui/$uid/$LABEL"
    else
        launchctl bootstrap "gui/$uid" "$plist" || fail "launchctl could not start the service from $plist."
        wait_for_server "$bin" "$HOME/Library/Logs/bagang.log"
    fi
}

register_linux() {
    bin="$1"
    command -v systemctl >/dev/null 2>&1 || fail "systemctl is not installed: the program is in place, but no service could be registered."
    units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    unit="$units/bagang.service"
    mkdir -p "$units"
    cat > "$unit.tmp" <<'EOF'
[Unit]
Description=Bagang engine

[Service]
ExecStart="%h/.local/bin/bagang" serve
Restart=on-failure
RestartSec=10

[Install]
WantedBy=default.target
EOF
    mv -f "$unit.tmp" "$unit"
    systemctl --user daemon-reload || fail "systemctl --user is not available: the program is in place, but no service could be registered."
    if systemctl --user is-active --quiet bagang.service; then
        say "the server was already running, and keeps the program it started with. Restart it to use the new one:"
        say "  systemctl --user restart bagang.service"
    else
        systemctl --user enable --now bagang.service || fail "systemctl could not start bagang.service."
        wait_for_server "$bin" "journalctl --user -u bagang.service"
    fi
    say "to keep it running after you log out: loginctl enable-linger \"\$USER\""
}

main() {
    [ "$#" -le 1 ] || fail "give at most one argument: the version to install."
    [ "$(id -u)" != "0" ] || fail "run this as your own user, not as root: Bagang installs under your home folder."
    [ -n "${HOME:-}" ] && [ -d "$HOME" ] || fail "HOME does not name a folder."
    command -v curl >/dev/null 2>&1 || fail "curl is not installed."
    command -v tar >/dev/null 2>&1 || fail "tar is not installed."

    target="$(detect_target)"
    if [ "$#" -eq 1 ]; then
        version="$(check_version "$1")"
    else
        version="$(newest_version)"
    fi
    name="bagang-$version-$target"
    base="${BAGANG_INSTALL_BASE_URL:-https://github.com/$REPO/releases/download}"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT INT TERM

    say "downloading $name"
    fetch "$base/$version/$name.tar.gz" > "$tmp/$name.tar.gz" || fail "could not download $name.tar.gz."
    fetch "$base/$version/$name.tar.gz.sha256" > "$tmp/$name.tar.gz.sha256" || fail "could not download the checksum file of $name.tar.gz."

    # The checksum file holds one line: the hash, two spaces, and the archive's name.
    expected="$(cut -d ' ' -f 1 < "$tmp/$name.tar.gz.sha256" | head -n 1)"
    named="$(sed -n '1s/^[0-9a-fA-F]*  *//p' < "$tmp/$name.tar.gz.sha256")"
    printf '%s\n' "$expected" | grep -Eqx '[0-9a-f]{64}' || fail "the checksum file of $name.tar.gz holds no checksum. Nothing was installed."
    [ "$named" = "$name.tar.gz" ] || fail "the checksum file names '$named', not $name.tar.gz. Nothing was installed."
    actual="$(sha256_of "$tmp/$name.tar.gz")"
    [ "$actual" = "$expected" ] || fail "the checksum of $name.tar.gz does not match: expected $expected, got $actual. Nothing was installed."

    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    program="$tmp/$name/bagang"
    [ -f "$program" ] && [ ! -L "$program" ] || fail "$name.tar.gz holds no program named bagang."

    bindir="$HOME/.local/bin"
    mkdir -p "$bindir"
    # A copy beside the target, then a rename: a running program is never written over.
    cp "$program" "$bindir/.bagang.new"
    chmod 755 "$bindir/.bagang.new"
    mv -f "$bindir/.bagang.new" "$bindir/bagang"
    say "installed $version as $bindir/bagang"

    case "$target" in
        *-apple-darwin) register_mac "$bindir/bagang" ;;
        *) register_linux "$bindir/bagang" ;;
    esac

    case ":${PATH:-}:" in
        *":$bindir:"*) ;;
        *) say "add $bindir to PATH to run bagang by name." ;;
    esac
    say "check it with: bagang status"
}

main "$@"
