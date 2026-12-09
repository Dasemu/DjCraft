# Releasing DjCraft

> Current flow: every merge into `main` is tagged `vX.Y.Z` by `.github/workflows/version.yml`, and
> `.github/workflows/release.yml` builds the Linux x86_64 tarball for that tag. The signed
> multi-platform pipeline described below (shared workflow, `release` branch) was replaced by it and
> remains in the git history.

A DjCraft release is built by GitHub Actions: `.github/workflows/release.yml` calls the ArtCraft
suite's shared release workflow (`storytold/craft-common-actions/.github/workflows/release.yml@main`),
which runs the scripts in `packaging/` on GitHub's runners and drafts a GitHub release. Nothing is
published until a maintainer publishes the draft.

## What gets built

| Platform | Built by | Files |
|---|---|---|
| Linux x86_64, aarch64 | `packaging/linux/package.sh` on Ubuntu 22.04 (glibc 2.35) | `djcraft-<v>-linux-<arch>.AppImage` (+ `.zsync`), `.deb`, `.rpm`, `.tar.gz` |
| Linux riscv64 | `packaging/linux/package.sh --formats "deb rpm tar"`, cross-compiled on Ubuntu 24.04 (glibc 2.39) | `djcraft-<v>-linux-riscv64.deb`, `.rpm`, `.tar.gz` |
| Flatpak x86_64, aarch64 | `packaging/linux/flatpak-bundle.sh`, from the Linux tarball | `djcraft-<v>-linux-<arch>.flatpak` |
| Arch Linux x86_64, aarch64 | the shared `arch-package` action, from the Linux tarball | `djcraft-<v>-linux-<arch>.pkg.tar.zst` (package name `ai.storyteller.djcraft`) |
| Windows x64, arm64 | `packaging/windows/package.ps1` (WiX 5), arm64 on GitHub's Windows 11 Arm runner | `djcraft-<v>-windows-<arch>.msi`, `djcraft-<v>-windows-<arch>-portable.zip` |
| macOS universal (Apple silicon + Intel) | `packaging/macos/package.sh`, then `packaging/macos/verify.sh`, on `macos-15` | `djcraft-<v>-macos-universal.dmg`, `djcraft-cli-<v>-macos-universal.zip` |

Every package holds both programs, `djcraft` (the desktop app) and `djcraft-cli`. The draft release
also gets `SHA256SUMS.txt`.

Why each one is on: DjCraft needs nothing from the system but ALSA on Linux (libasound), so the
riscv64 cross build works with the suite's riscv64 toolchain; the Flatpak and Arch packages only
repackage the Linux tarball (the shared workflow always builds the Flatpak; it has no switch for it);
Windows arm64 builds natively on GitHub's free Arm runner.

Not built, on purpose (the inputs in `.github/workflows/release.yml` turn them off):

- **WebAssembly** (`has-web: false`): DjCraft has no web app.
- **FreeBSD** (`has-freebsd: false`): the MIDI library, midir, has no FreeBSD backend, so the app does
  not compile there. Turning it on needs the MIDI dependency gated by platform first.

The installers register DjCraft for audio files (MP3, FLAC, WAV, Ogg, M4A, AAC, AIFF) only as an
"Open with" choice, never as the default program: `MimeType=` in the Linux desktop entry and
`OpenWithProgids` on Windows. The macOS app declares no document types, because the windowing
layer does not pass Finder's "open this file" event to the app (see `packaging/macos/Info.plist.in`).

## Cutting a release

1. On `main`, set the version: `cargo xtask version set 0.2.0` (or `0.2.0-rc.1` for a pre-release).
   It rewrites `[workspace.package] version` in `Cargo.toml` and the workspace members' entries in
   `Cargo.lock`, and nothing else. `cargo xtask version` prints the current one. Update
   `CHANGELOG.md`, open a pull request and merge it.
2. Fast-forward the `release` branch to that commit and push it:
   `git push origin main:release`.
3. The **Release** workflow runs. With the signing secrets set (below) it builds and signs every
   package and creates the draft release `v0.2.0`, titled "DjCraft v0.2.0", with notes generated
   from the merged pull requests. A version with a `-` suffix is marked as a pre-release.
4. Check the draft (try the packages, edit the notes) and publish it. Publishing creates the tag.

Pushing `release` again with the same version replaces the draft's files. A version that was
already published is refused: bump it first.

## Signing, and what happens without it

Signing secrets go in the repository's `release` environment (Settings > Environments > release),
which the signing jobs bind only on the `release` branch:

| Secrets | Signs |
|---|---|
| `APPLE_CERTIFICATE` (base64 .p12 of a Developer ID Application certificate), `APPLE_CERTIFICATE_PASSWORD`, `KEYCHAIN_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` (app-specific password), `APPLE_TEAM_ID` | macOS: code signature with the hardened runtime, notarization, stapled ticket |
| `WINDOWS_CERTIFICATE` (base64 .pfx) and `WINDOWS_CERTIFICATE_PASSWORD`, **or** all of `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE` (Azure Trusted Signing) | Windows: Authenticode on both `.exe` files and the `.msi` |
| `LINUX_SIGNING_KEY` (an ASCII-armoured OpenPGP signing subkey without a passphrase) | Linux: rpm signatures, `.asc` signatures of the other Linux files, `SHA256SUMS.txt.asc`, `release-signing-key.asc` |

The repository has none of them today. The shared workflow treats them like this:

- **On the `release` branch**, its macOS and Windows jobs fail when their secrets are empty, rather
  than ship unsigned installers (`Require signing secrets on the release branch`, lines 372 and 538
  of craft-common-actions `.github/workflows/release.yml` at `d60572a`), and the draft-release job
  then does not run (line 1632). That would cost an hour of builds for nothing, so DjCraft's
  workflow checks the secrets first: its `Signing secrets` job stops the run within seconds and
  lists what is missing. Linux signing is optional: without `LINUX_SIGNING_KEY` the release is
  drafted with unsigned Linux packages and a warning.
- **Anywhere else** the workflow runs the shared workflow's dry run, which never needs a secret:
  the nightly run on `main`, and **Actions > Release > Run workflow** on `main` or any other branch
  or tag. It builds the Linux (x86_64, aarch64, riscv64), Flatpak, Arch Linux and Windows (x64,
  arm64) packages unsigned (the Windows signing script leaves files unsigned with a warning) and
  keeps them as artifacts of the run (`release-linux-x86_64`, `release-windows-x64`, ...). A dry
  run builds no macOS package (the shared workflow skips the macOS jobs in a dry run, line 352)
  and drafts no release. This is how to get test builds before the secrets exist.

So, without secrets there are unsigned Linux, Flatpak, Arch and Windows builds every night and on
demand, and no macOS build and no GitHub release. Once the macOS and Windows secrets are set, the
next push to `release` produces the full, signed draft; nothing in this repository needs to change.

An unsigned Windows build makes SmartScreen warn on first start ("Windows protected your PC" >
More info > Run anyway). The macOS build is only ever made signed.

## Repository settings the release needs

- **Actions may call storytold's workflows.** Settings > Actions > General: allow all actions and
  reusable workflows, or allow `storytold/*` plus the actions those workflows use
  (`actions/*`, `step-security/*`, `Swatinem/rust-cache`). The shared workflows are public; a
  public repository outside the storytold organisation can call them.
- **The `release` branch.** Create it from `main`. Protect it so only maintainers can push.
- **The `release` environment.** Created on first use; add the secrets above to it and, if wanted,
  required reviewers and a deployment-branch rule limiting it to `release`.
- **Workflow permissions.** The default `GITHUB_TOKEN` permissions can stay read-only: the release
  job grants itself `contents: write` (to draft the release) and `packages: write` (the shared
  Flatpak job declares it; DjCraft pushes no container image, as it has no
  `packaging/linux/flatpak-oci.sh`).
- **Runners.** Every job runs on GitHub's free runners for public repositories (`ubuntu-22.04`,
  `ubuntu-22.04-arm`, `ubuntu-24.04`, `windows-latest`, `windows-11-arm`, `macos-15`).

## Other workflows around a release

- **Packaging lint** (`.github/workflows/packaging-lint.yml`) runs on changes to the workflows,
  `packaging/` or the icons: actionlint, shellcheck, the PowerShell parser, desktop-file-validate,
  appstreamcli, XML checks, `packaging/check-workflow-inputs.py` (every input DjCraft passes to a
  shared workflow is one it declares) and the Windows installer's installation-policy check.
- **Windows ARM64** (`.github/workflows/windows-arm64.yml`), nightly and on `release`: builds the
  ARM64 MSI, installs it on an ARM64 runner, runs `djcraft-cli --version` there and uninstalls it.

## Building packages locally

```sh
packaging/linux/package.sh                    # AppImage, deb, rpm, tar.gz in dist/release (needs nfpm)
packaging/linux/package.sh --formats tar      # just the tarball
packaging/linux/flatpak-bundle.sh             # .flatpak from that tarball (needs flatpak-builder)
packaging/macos/package.sh --arch aarch64     # on a Mac; ad-hoc signed without a signing identity
pwsh packaging/windows/package.ps1 -Arch x64  # on Windows, with WiX 5
packaging/icons.sh                            # re-render assets/app-icon/ from assets/icon.svg
```

The packaging scripts read the version from `Cargo.toml` and compile the build's version, commit
and date into both programs (`DJCRAFT_VERSION`, `DJCRAFT_BUILD_SHA`, `DJCRAFT_BUILD_DATE`, set by
`packaging/env.sh` or the release workflow). The About window shows them; `djcraft --version`
prints them and `djcraft-cli --version` prints the version.
