# Security policy

## Reporting a vulnerability

Report a vulnerability privately through this repository's
[security advisories](https://github.com/FerroApps/DjCraft/security/advisories/new). Do not open a
public issue or pull request for it, and do not post details in a discussion or chat.

Please include what you can of: the affected version or commit, the platform, a file or a sequence
of steps that triggers the problem, and what an attacker gains.

## Scope

DjCraft opens files it did not create: audio files and their tags, playlists and library exports
from other software, and controller mapping files. A crash, hang, out-of-bounds read or unbounded
allocation caused by such a file is a security bug here, not just a defect. So is anything that
lets a file or a MIDI device read or write outside the folders the user chose.

## Supported versions

Fixes land on `main` and ship in the next release. There are no long-term support branches yet.
