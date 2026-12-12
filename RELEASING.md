# Publishing an installer

This repository hosts Sloppy CLI and Sloppy Plugins Management downloads and
installation documentation. It does not update Sloppy.app.

1. Obtain the installer from the release producer for each supported architecture.
2. Verify Developer ID signatures, notarization and the stapled ticket. Development
   installers with ad-hoc app signatures must not be published as production releases.
3. Install on a clean supported Mac, check `sloppy --version`, launch the companion,
   pair with Sloppy and exercise a plugin installation and removal.
4. Review the matching README and release notes. Create a version tag and upload
   the installers and their SHA-256 files to the GitHub release manually.

The installation docs expect `sloppy-cli-VERSION-macos-arm64.pkg` and/or
`sloppy-cli-VERSION-macos-x86_64.pkg`. The installer places the command in
`/usr/local/bin` and the companion in `/Applications`. It must not include or
replace Sloppy.app, write shell profiles, or bundle plugin installations.

The source repository's origin is authoritative. Mirror copying leaves GitHub
changes uncommitted; review, commit and push those changes separately before
creating a release. Signing/notarization secrets do not belong in either mirror.
