# Security policy

Lunfa is an unofficial Signal client, not affiliated with Signal Messenger LLC. It is
early work: there is no release yet, so only the `main` branch is supported.

## Reporting a vulnerability

Please report it privately: on GitHub, open the **Security** tab of this repository
and choose **Report a vulnerability**. Don't open a public issue, and don't post
details anywhere public until a fix is out.

Include what you can:
- what the problem is and what an attacker could do with it;
- how to reproduce it (the commit, OS, and steps);
- whether you have seen it exploited.

Never include real phone numbers, safety numbers or message content in a report.
Use the demo backend (`--backend demo`) or Signal's staging servers to show the
problem.

Lunfa is maintained by one person, so answers are best effort. You should hear back
within a week.

## In scope

Lunfa's own code: the core, the presage backend glue, the CLI, the desktop app and
the MCP policy layer (for example a way around its deny-by-default grants).

Bugs in Lunfa's dependencies (presage, libsignal-service-rs, libsignal) belong to
those projects. If you find one through Lunfa, report it to them as well, following
their own security policies.
