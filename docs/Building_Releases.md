# Building the Releases

One command builds DB Viewer for Linux and Windows and packs both, ready to
publish.

## What you need

- **podman**, which Fedora has installed. On other systems:
  `sudo dnf install podman` (Fedora) or `sudo apt install podman` (Ubuntu,
  Debian).
- About 10 GB of free disk space for the build images.

Nothing else: the compilers and everything they need come in the podman
images, which the script downloads or builds by itself the first time.

## Build

1. Commit your changes (the script refuses to run otherwise, so the files
   always match a commit):

   ```bash
   git add <the changed files>
   git commit -m "What changed"
   ```

2. Run, from the project folder:

   ```bash
   packaging/make_release.sh
   ```

   The first run takes 10 to 20 minutes (it downloads and builds the
   images); later runs take a few minutes. It runs all tests first, for
   Linux and for Windows, and stops if one fails.

3. The finished files are in `target/distribution-release-builds/`:

   | File | For |
   |---|---|
   | `db_viewer-<version>-linux-x86_64.tar.gz` | Linux |
   | `db_viewer-<version>-linux-x86_64.tar.gz.sha256` | its checksum |
   | `db_viewer-<version>-windows-x86_64.zip` | Windows 10 and 11 |
   | `db_viewer-<version>-windows-x86_64.zip.sha256` | its checksum |

   A new run replaces the files of the same version.

The programs alone (without packing) are also kept, each in a folder named
after its system:

```
target/builds/linux-x86_64/release/db_viewer
target/builds/windows-x86_64/x86_64-pc-windows-gnu/release/db_viewer.exe
target/builds/windows-x86_64/x86_64-pc-windows-gnu/release/db_viewer-cli.exe
```

## Try it

- **Linux**: unpack the archive and run `./install.sh`, or start
  `db_viewer` from the unpacked folder directly.
- **Windows**: copy the zip to a Windows computer, unpack it and
  double-click `db_viewer.exe`. Windows may warn about an unknown
  publisher: choose "More info" and "Run anyway".

## Publish a new version

1. Set the new version in `Cargo.toml` (`version = "1.2.0"`), and in
   `CHANGELOG.md` rename "Unreleased" to the version and date
   (`## 1.2.0 – 2026-12-15`). Commit.
2. Build as above.
3. Tag the commit and push the tag:

   ```bash
   git tag -a v1.2.0 -m "DB Viewer 1.2.0"
   git push origin main v1.2.0
   ```

4. On GitHub, open the repository's **Releases** page, click **Draft a new
   release**, choose the tag, paste the version's part of `CHANGELOG.md` as
   the description, drag the four files from
   `target/distribution-release-builds/` (the two archives and their
   `.sha256` files) into it and click **Publish release**.

## If something goes wrong

| Message | What to do |
|---|---|
| "The working tree has uncommitted changes" | Commit them first (step 1). |
| A test fails | The script stops before packing; fix the problem, commit, run again. |
| "The binary needs glibc …" | A Linux build came out too new for older systems; this should not happen with the script's container. Report it as a bug. |
| `podman: command not found` | Install podman (see above). |
| Disk full | Remove DB Viewer's build images: `podman rmi db_viewer-windows-build docker.io/library/rust:1.95-bullseye docker.io/library/rust:1.95-trixie`. The script gets them again when needed. |

Details of how the builds work (the containers, the Windows tests with Wine,
building one system by hand) are in IMPLEMENTATION.md under "Making a
release" and "Release builds with podman".
