# Security policy

Grain asks for Full Disk Access and moves files to the Trash. A bug that could remove, expose or corrupt someone's data is treated as a security issue.

## Reporting a vulnerability

Please **don't open a public issue**. Report it privately through GitHub instead: go to the repository's **Security** tab and choose **Report a vulnerability**, or use [this link](https://github.com/ajayuhjain89/grain/security/advisories/new).

Please include:

- what you found, and what an attacker or a bug could do with it
- steps to reproduce, ideally with a small fixture folder rather than real data
- your macOS version and Mac model, and the Grain commit or version

You'll get a reply within a week. Once a fix is ready, it will be released, and with your permission you'll be credited in the advisory.

## What counts

- Anything that removes, moves or changes a file the user didn't choose, or bypasses the Trash.
- A cleanup rule or suggestion that could mark important data as safe to remove.
- Reading or exposing file contents beyond what the duplicate check and on-device relevance need.
- Any network connection made by Grain. It should make none.
- Crashes caused by crafted file names, paths, metadata or snapshot and history files.

## Supported versions

Security fixes go into the latest release, and to the `main` branch first. The website's [security page](https://grain-eight-jet.vercel.app/security) explains what Grain reads, keeps and never does.
