# Security

## Reporting a problem

Don't open a public issue for a security problem. Report it privately through
[GitHub's private vulnerability reporting](https://github.com/butialabs/localwi/security/advisories/new)
(the Security tab, then Report a vulnerability).

Include what you found, how to reproduce it, and your Localwi version (Preferences > Updates) and
Windows version. We reply in the advisory and credit you in the fix unless you'd rather not.

## Supported versions

Fixes go into the latest release only, and the in-app updater delivers them, so please check that
the problem still happens there.

## Scope

Localwi is a development tool for one Windows account on one computer. Some trade-offs are
deliberate: databases without passwords by default, Mailpit without a login, and Localwi trusting
its own folder. The README's [Security notes](https://github.com/butialabs/localwi#security-notes)
describe them. Reports of a way around those limits, or of a risk they don't mention, are welcome.
