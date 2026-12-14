# Sloppy CLI and Plugins Management

Sloppy is a desktop companion with configurable actions, shortcuts, system
controls and reminders. Plugins add integrations with other applications.
Sloppy itself receives their messages and action definitions; it does not download
or execute plugin code.

## Installation

Download the package for your Mac from
[Sloppy CLI releases](https://github.com/sloppy-plugins/cli/releases). The installer
places `sloppy` in `/usr/local/bin` and **Sloppy Plugins Management** in Applications.
It does not replace Sloppy.app or edit shell profiles. Sloppy.app is installed
separately. The companion tools run outside Sloppy's App Store sandbox.

Release installers must be Developer ID signed and notarized. Locally built,
unsigned development packages are for local testing and are identified as such.

## Connect to Sloppy

1. Open Sloppy, then enable **Settings → Service → Enable Sloppy service server**.
2. Run `sloppy pair` in Terminal. For a different port or a remote receiver, use
   `sloppy pair https://HOST:PORT`.
3. Compare the displayed certificate fingerprint with Sloppy's Service settings
   before trusting it. Approve the **Sloppy CLI** connection in Sloppy's bubble.

Pairing stores a private connection file in the CLI's Application Support folder.
The CLI never reads or writes Sloppy's sandbox container. Certificate changes
require explicit verification; an approved CLI can refresh the bearer token after
a receiver restart. Use `--connection-file PATH` for a separate pairing.

## Manage plugins

Open **Sloppy Plugins Management** from Applications, or run:

```sh
sloppy plugins manage
sloppy plugins refresh
sloppy plugins browse
sloppy plugins install testing
sloppy testing
```

The companion provides Installed, Browse and Catalogues views. It installs pinned
Git, npm and PyPI releases and makes private copies of folders selected through
**Load Local**. It checks runtimes, prepares environments and dependencies, shows
progress and allows cancellation. CLI equivalents include:

```sh
sloppy plugins load ./my-plugin
sloppy plugins install testing@0.1.0
sloppy plugins update testing@0.1.0 0.2.0
sloppy plugins remove testing@0.1.0
sloppy plugins add-catalogue https://github.com/OWNER/CATALOGUE.git
sloppy plugins list
sloppy plugins use testing@0.2.0
```

Use the versions actually listed by `browse`; the versions above illustrate the
syntax. Multiple versions can coexist. `sloppy PLUGIN` launches its selected
default version; `sloppy PLUGIN@VERSION` selects an exact version.

Replacement and removal require Sloppy to be connected so affected Actions can be
reviewed. Supported Actions migrate to the replacement, including an already
installed version; unsupported Actions are listed before removal. Connected
sessions block the operation. After reviewing them, use the companion's
**Disconnect and Continue** control or CLI `--force-disconnect`. `--yes` accepts
the CLI's displayed review without an interactive prompt.

New plugins can be installed while Sloppy is closed. The companion shows pending
registrations and **Register with Sloppy…**; the CLI prints the pending status.
After connecting, use that button or `sloppy plugins sync`. Synchronization reviews
any changed Actions before committing. A pending registration is durable across
restarts and network failures. Sloppy's Plugins tab lists registered names and
versions and links to this guide.

## Uninstall

Remove plugin versions through the companion or `sloppy plugins remove` first to
clean up their registrations and Actions. Then remove the companion application
and `/usr/local/bin/sloppy`. Installed plugin files and private identities remain
in `~/Library/Application Support/Sloppy` until explicitly removed. Removing the
tools does not uninstall Sloppy.app.

## Build from source

This repository contains the complete CLI and companion source. It builds without
Sloppy's source code or a private repository credential. The shared protocol,
security and installation engine are portable Rust; the companion UI uses AppKit.
Sloppy remains a separately installed application, contacted through its service API.

On macOS, install Xcode, Python 3.11 or newer and rustup, then run:

```sh
make deps
make check rust-check
make manager-build
make management-check
make package
```

`make build` builds the portable command and manager backend without Swift.
`make package` produces a local development installer under `dist/`; it must not
be published. `make release` produces a Developer ID signed, notarized installer.
The [release workflow](.github/workflows/release.yml) defines the signing and
publication jobs. Maintainer setup instructions are kept in the source repository.

For a future release, bump the shared CLI and companion version before committing:

```sh
make version-bump                 # patch, for example 0.1.0 → 0.1.1
make version-bump BUMP=minor       # for example 0.1.0 → 0.2.0
make version-bump BUMP=major       # for example 0.1.0 → 1.0.0
make version-bump VERSION=1.2.3    # an explicit higher stable version
```

Choose one command. It updates `Cargo.toml` and the workspace package entries in
`Cargo.lock` offline, preserving dependency versions. The installer and companion
bundle versions follow the workspace version automatically. Commit and publish
through the normal source/mirror workflow, then tag the GitHub commit `vX.Y.Z`.
The bump target does not create commits, tags, or releases.

The repository is MIT licensed. The small SDK setup bootstraps in `vendor/sdk`
are pinned to a public SDK commit and retain their original license; they are
checked by `make check` and updated using `scripts/vendor-sdk.py --commit SHA`.
