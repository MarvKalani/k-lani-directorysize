# Security Policy

## Supported versions

The 0.1.x release series of **K-LANI DirectorySize** receives security fixes. Upgrade to v0.1.2612121 or later for fixes to file selection in the terminal Cleanup view and the desktop Commander toolbar.

## Report a vulnerability

Please report security issues privately through the repository's [vulnerability reporting form](https://github.com/MarvKalani/k-lani-directorysize/security/advisories/new). Include the affected version, operating system, steps to reproduce the issue, expected behavior and observed impact. Keep vulnerability details private while we investigate.

We usually acknowledge reports within seven days and publish a GitHub Security Advisory after a fix is available.

## Automated checks

The security workflow runs on pull requests, pushes to `main` and every Monday at 05:17 UTC. It can also be started manually. [Security workflow](.github/workflows/security.yml)

- Gitleaks scans Git history for secrets.
- `cargo-deny` checks RustSec advisories, licenses, dependency bans and package sources. Advisory failures are informational on pull requests. [Dependency policy](deny.toml)
- GitHub CodeQL analyzes Rust, JavaScript/TypeScript and GitHub Actions workflows with the `security-extended` query suite.
- Dependabot checks for Cargo and GitHub Actions updates weekly and npm updates monthly. [Dependabot configuration](.github/dependabot.yml)

## Verify a release

The release workflow scans the staged CLI and GUI executables with ClamAV before publication. It attests the individual executables using GitHub build provenance and publishes npm packages with `--provenance`. [Release workflow](.github/workflows/release.yml)

Extract the release archive and run the appropriate command from the directory containing the executable. Substitute the GUI executable name to verify the desktop app. [GitHub CLI verification guide](https://cli.github.com/manual/gh_attestation_verify)

```sh
# Windows (PowerShell)
gh attestation verify ./k-dirsize.exe --repo MarvKalani/k-lani-directorysize

# Linux or macOS
gh attestation verify ./k-dirsize --repo MarvKalani/k-lani-directorysize
```

Binary distributions include third-party notices in `THIRD-PARTY-LICENSES.txt` and Rust standard library notices in `RUST-STD-COPYRIGHT.html`. [Dependency register](docs/ABHAENGIGKEITEN.md)

## File operations and input handling

- The default delete action moves entries to the trash. Permanent deletion requires an explicit choice. Path checks protect filesystem roots, the user's home directory and designated system directories, and reject paths containing a parent-directory component (`..`).
- When creating archives, names beginning with a hyphen are passed to `tar` or `zip` with a `./` prefix. On Linux, `tar` also receives `--force-local` so it treats archive paths containing a colon as local paths.
- On Windows, the desktop app opens files by passing the path to Explorer. Folder pickers receive the initial path through an environment variable on Windows or an AppleScript argument when using `osascript` on macOS.
- The terminal UI and the file tree printed by `k-dirsize scan` replace terminal control characters and Unicode bidirectional formatting controls in displayed names.
- The MCP server starts in read-only mode. Use `--root <DIR>` to restrict its scope and `--allow-trash` to enable recoverable moves. For build-only access, use `--root <DIR> --allow-cargo-trash`. This authorizes the agent to execute plans only for eligible idle Rust incremental caches within scope, without a second UI confirmation. The configured root itself is protected. Emptying the user’s trash requires `--allow-empty-trash` and permanently removes eligible items. It limits incoming messages to 1 MiB and batches to 32 requests. The trash action protects the user's home directory and the credential directories `.ssh`, `.gnupg`, `.aws` and `.kube` within it. [MCP guide](docs/MCP.md)


## Optional advice and local history

The direct AI panel uses fixed provider endpoints, sends only after reviewing and confirming each request, and treats replies as text. User-entered text and optionally relative paths may identify sensitive information. [Provider setup](docs/MCP.md#direct-advice-in-the-desktop-app)

With persistent activity logging enabled, cleanup receipts also append the UTC day, completed item count, processed bytes and observed free-space change to `cleanup-history.tsv` beside the log. This file contains no paths or prompts. Clearing the activity log also clears these summaries.
