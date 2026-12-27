# Install Mímir

You are a coding agent, and your user asked you to install Mímir on this computer. Mímir is a searchable library for links, notes, code snippets, screenshots, and files. It has a desktop app (`mimir-desktop`), a command line tool (`mimir`), and a local server (`mimir-server`) that stores everything on this computer.

Do these steps yourself instead of handing commands to the user. If a step fails, show the user the error and stop.

- Everything goes into the user's home folder. You do not need `sudo` or administrator rights. Ask before you use them.
- Never delete or overwrite an existing Mímir library or its settings. On Linux and macOS they are in `~/.local/share/mimir` and `~/.config/mimir`. On Windows they are in the same folders inside `%USERPROFILE%`.
- If `mimir` is already installed, tell the user and ask before you replace it. Quit the desktop app first with `mimir quit`. The library stays where it is.

## 1. Install the programs

Choose the section for this computer. If it is none of these, use [From source](#from-source).

### Linux (x86_64 or arm64)

Run this as one script. It downloads the latest release, checks it, and installs it into `~/.local/bin`.

```sh
set -eu
repo=https://github.com/abdrakhmanovzh/mimir/releases
tag=$(curl -fsSLo /dev/null -w '%{url_effective}' "$repo/latest" | sed 's|.*/||')
case $(uname -m) in
  x86_64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) echo "No download for $(uname -m). Build from source." >&2; exit 1 ;;
esac
name="mimir-desktop-$tag-$arch-unknown-linux-gnu"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
curl -fsSLO "$repo/download/$tag/$name.tar.gz"
curl -fsSLO "$repo/download/$tag/SHA256SUMS.txt"
grep "  $name.tar.gz\$" SHA256SUMS.txt | sha256sum -c -
tar -xzf "$name.tar.gz"
cd "$name"
./mimir --help >/dev/null
./mimir-server --help >/dev/null
bin="$HOME/.local/bin"
mkdir -p "$bin"
install -m 755 mimir mimir-server "$bin/"
if ./mimir-desktop --help >/dev/null; then
  share="${XDG_DATA_HOME:-$HOME/.local/share}"
  mkdir -p "$share/applications" "$share/icons/hicolor/scalable/apps"
  install -m 755 mimir-desktop "$bin/"
  sed "s|^Exec=mimir|Exec=\"$bin/mimir\"|" mimir.desktop > "$share/applications/mimir.desktop"
  install -m 644 mimir.svg "$share/icons/hicolor/scalable/apps/"
  echo "Installed Mímir $tag with the desktop app."
else
  echo "Installed Mímir $tag without the desktop app."
fi
```

- **"Installed without the desktop app"**: this system is too old for the prebuilt app, usually because its glibc is older. The command line tool and the server still work. Tell the user, and offer to build the app [from source](#from-source).
- **`mimir` or `mimir-server` fails with a `GLIBC` error**: nothing was installed. Build [from source](#from-source).
- **`libstdc++.so.6` is missing**: ask the user before you install it with the system package manager (`libstdc++6` on Debian and Ubuntu, `libstdc++` on Fedora).

### Windows (x64)

Run this in PowerShell.

```powershell
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$repo = "https://github.com/abdrakhmanovzh/mimir/releases"
$tag = (Invoke-RestMethod "https://api.github.com/repos/abdrakhmanovzh/mimir/releases/latest").tag_name
$name = "mimir-desktop-$tag-x86_64-pc-windows-msvc"
$tmp = Join-Path $env:TEMP "mimir-install-$PID"
New-Item -ItemType Directory $tmp | Out-Null
Invoke-WebRequest "$repo/download/$tag/$name.zip" -OutFile "$tmp\$name.zip"
Invoke-WebRequest "$repo/download/$tag/SHA256SUMS.txt" -OutFile "$tmp\SHA256SUMS.txt"
$expected = ((Select-String -Path "$tmp\SHA256SUMS.txt" -SimpleMatch "$name.zip").Line -split "\s+")[0]
$actual = (Get-FileHash "$tmp\$name.zip" -Algorithm SHA256).Hash
if ($actual -ne $expected) { throw "The checksum does not match." }
Expand-Archive "$tmp\$name.zip" -DestinationPath $tmp
$bin = "$env:LOCALAPPDATA\Programs\Mimir"
New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item "$tmp\$name\*.exe" $bin -Force
Remove-Item $tmp -Recurse
$path = [Environment]::GetEnvironmentVariable("Path", "User")
if (($path -split ";") -notcontains $bin) {
  [Environment]::SetEnvironmentVariable("Path", "$bin;$path", "User")
}
$env:Path = "$bin;$env:Path"
mimir --help
```

If a program reports that `VCRUNTIME140.dll` or `MSVCP140.dll` is missing, ask the user before you run `winget install Microsoft.VCRedist.2015+.x64`.

### From source

Use this on macOS, which has no download yet, and on systems the downloads do not support. It needs Git, [Rust](https://rustup.rs), and a C/C++ compiler (on macOS, `xcode-select --install`). Ask the user before you install any of them. The build takes several minutes.

```sh
git clone https://github.com/abdrakhmanovzh/mimir.git
cd mimir
cargo install --path crates/mimir-server --locked
cargo install --path crates/mimir-cli --locked
cargo install --path crates/mimir-desktop --locked
```

The programs go into `~/.cargo/bin`.

## 2. Check that it works

If `mimir` is not found, its folder is not on the `PATH`. Use the full path for now, and ask the user before you edit their shell settings to add it.

```sh
mimir facets
```

This prints the number of saved items. If no server is running, the command starts one for as long as it needs it.

## 3. Learn to use it

Install the Mímir skill for yourself, so that you can save and find things for the user. Pick the option for the agent you are:

| Agent | Command |
|---|---|
| Claude Code | `mimir skill install --claude` |
| Codex | `mimir skill install --codex` |
| Cursor | `mimir skill install --cursor` |
| OpenCode | `mimir skill install --opencode` |
| Any other agent | `mimir skill install --agents`, which uses `~/.agents/skills` |

`mimir skill print` shows the same instructions, so you can use them now without a restart.

If you cannot run commands in normal use, connect the MCP server instead. The command is `mimir` with the argument `mcp`.

## 4. Open it

If the desktop app is installed and this computer has a screen, open it:

```sh
mimir start
mimir show
```

## 5. Tell the user

Keep it short:

- What you installed, which version, and where.
- Anything you skipped, and why.
- That everything they save stays on this computer, and AI tagging is off until they turn it on.
- Two things to try: "Save this link to Mímir" and "Find what I saved about …".

To use a server on another machine, read [Self-hosting](https://github.com/abdrakhmanovzh/mimir#self-hosting--remote-profiles).
