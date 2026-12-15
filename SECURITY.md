# Security Policy

The security of Sim Display and its users is important. This document explains which versions receive security updates and how to report vulnerabilities responsibly.

## Supported Versions

Security fixes are prioritized for the latest stable release.

| Version | Supported |
| --- | --- |
| Latest stable release | Yes |
| Older releases | No |
| Development builds | No guaranteed support |

Users are encouraged to update to the latest stable version before reporting a vulnerability. Older releases may contain security issues that have already been addressed in a newer version.

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues, discussions, or pull requests.**

To report a potential security vulnerability, use GitHub's private vulnerability reporting feature:

**[Report a vulnerability](https://github.com/AbayDominik/simdisplay/security)**

Reports submitted through this feature are visible privately to the repository maintainers rather than being published as public issues.

When submitting a report, please include as much of the following information as possible:

- **Summary:** A clear description of the potential vulnerability.
- **Affected versions:** The Sim Display version or build where the issue was discovered.
- **Environment:** Your Windows version and relevant system configuration.
- **Reproduction steps:** A clear explanation of how the issue can be reproduced.
- **Impact:** What could happen if the vulnerability were exploited.
- **Additional information:** Relevant logs, screenshots, or proof-of-concept material, where appropriate.

Please remove passwords, authentication tokens, personal information, and other sensitive data from any attached files.

Incomplete reports are still welcome. You do not need to provide every detail to report a suspected vulnerability.

## Scope

This policy covers security vulnerabilities affecting:

- The Sim Display graphical application.
- The command-line interface.
- The Windows installer and portable distribution.
- The automatic update mechanism and downloaded update packages.
- The repository's release and build processes.

In particular, vulnerabilities affecting the integrity of application updates or allowing unintended execution of code are important to report.

Ordinary application bugs, crashes, display compatibility issues, and feature requests should be submitted through the regular [GitHub Issues](https://github.com/AbayDominik/simdisplay/issues) page instead.

## What Happens After a Report?

Once a report is submitted, the maintainer will review the information and investigate the issue.

Depending on the findings, the process may include:

1. Reviewing the report and determining whether the issue represents a security vulnerability.
2. Requesting additional information if necessary.
3. Investigating the affected code and developing a fix where appropriate.
4. Testing the fix and preparing an updated release.
5. Coordinating public disclosure once the issue has been addressed.

Response and resolution times depend on the complexity and severity of the issue. No fixed response or resolution time is guaranteed.

## Responsible Disclosure

Please give the maintainer a reasonable opportunity to investigate and address a reported vulnerability before publicly disclosing technical details.

Avoid publishing exploit details or sharing information that could put other Sim Display users at risk while an issue remains unresolved.

Security researchers are expected to conduct testing responsibly and only on systems they own or have explicit permission to test.

## Security Updates

Security-related fixes will be included in application updates and documented in the relevant release notes.

Users should install updates from the official [GitHub Releases](https://github.com/AbayDominik/simdisplay/releases) page.

Sim Display's built-in updater enforces the following integrity and transport controls before applying any update:

- Pins update API and download requests to official GitHub HTTPS hosts (`api.github.com`, `github.com`, and `*.githubusercontent.com`) with HTTPS-only redirects.
- Verifies release checksum files with a pinned **Minisign (Ed25519)** public key before trusting any asset hash.
- Verifies downloaded installers and portable archives against their signed **SHA-256** checksums both on download and immediately before installation.
- Stages downloads in ACL-restricted directories (Administrators/SYSTEM-only with protected DACLs when running elevated) and refuses symlink/reparse-point targets.

Local GUI-to-daemon communication uses an authenticated, current-user-only Windows Named Pipe with per-session random bearer tokens, and elevated instances de-elevate launched games and hook commands.

## Bug Bounty

Sim Display does not currently operate a formal bug bounty or security rewards program. Submitting a valid security report does not guarantee monetary compensation.

## Acknowledgements

Thank you to everyone who responsibly reports vulnerabilities and helps improve the security and reliability of Sim Display.

Every responsible report is appreciated.