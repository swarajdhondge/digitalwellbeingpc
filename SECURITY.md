# Security Policy

## Data safety statement

Pulse (DigitalWellbeingPC) is designed to be private by construction. **All data stays local** on your device, in a locked file in Pulse's own folder. There are no accounts, no cloud sync, no telemetry and no remote data collection. The only outbound network call is the update check against the latest release page of this repository on GitHub (HTTPS only; the Microsoft Store version updates through the Store). On Windows and macOS an update package is installed only when its Ed25519 signature is good for the key built into Pulse. See [PRIVACY.md](PRIVACY.md) for details.

The full version runs one service for the whole PC with admin rights (SYSTEM on Windows, root on Linux). Its limits hold against a normal user. An admin of the PC can always remove Pulse and can reach its data.

## Supported versions

Security fixes are applied to the latest released version. Please update to the newest release before reporting an issue.

| Version | Supported |
|---|---|
| 3.0.x (latest) | ✅ |
| < 3.0 | ❌ |


## Reporting a vulnerability

Please report security vulnerabilities **privately**: do not open a public
issue for anything exploitable.

- Preferred: use GitHub's **[Private vulnerability reporting](https://github.com/swarajdhondge/digitalwellbeingpc/security/advisories/new)**
  (Security → Report a vulnerability).
- Alternatively, email **tosdhondge@gmail.com** with the subject
  `SECURITY: Pulse`.

Please include:

- A description of the vulnerability and its impact.
- Steps to reproduce (proof-of-concept if possible).
- Affected version and your environment (operating system and version, and which build: Store, Setup.exe, MSI, dmg, deb or rpm).

### What to expect

- Acknowledgement within **7 days**.
- An assessment and, if confirmed, a fix timeline.
- Credit in the release notes once a fix ships, unless you prefer to remain
  anonymous.

Thank you for helping keep Pulse and its users safe.
