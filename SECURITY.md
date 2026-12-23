# Security

Please report a problem privately: on GitHub, open the Security tab and choose "Report a vulnerability". Do not put it in a public issue.

What Ugot promises, each checked by a test:

- Mail is kept in an encrypted database on your Mac. The key and all passwords are in the macOS Keychain.
- A message cannot run scripts, and makes no request to anybody while its images are hidden (`crates/app/tests/webview.sh`).
- No AI model and no AI app can send mail (`crates/ai/tests/safety.rs`).

The keys in `crates/mail/tests/fixture/certs` belong to a test server and protect nothing.
