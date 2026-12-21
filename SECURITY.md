# Security policy

Tunecraft changes system settings and runs as root when it does, so security
problems matter even in early versions.

## Supported versions

Tunecraft is in early development. Only the latest release and the `main`
branch receive fixes.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub: open the
**Security** tab of the repository and choose **Report a vulnerability**. Do
not open a public issue.

Include what you found, how to reproduce it, and the output of
`tune --version` and `tune info --json`.

You can expect a first reply within a week. Once a fix is released, the
advisory is published, with credit to you unless you prefer otherwise.

## Scope

Examples of what counts as a vulnerability:

- changing a setting, or writing any file, without root;
- writing outside the paths Tunecraft owns, for example through path
  traversal in a state file, a snapshot or `--root`;
- running a program other than the ones Tunecraft allows, or passing it
  arguments an attacker controls;
- a snapshot or revert that restores attacker-controlled content.

Settings that are valid but a poor choice for a machine are not
vulnerabilities; please open a normal issue for those.
