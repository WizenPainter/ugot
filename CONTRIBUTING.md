# Contributing to Ugot

Thank you for looking. Reports, ideas, translations and code are all welcome.

## Without code

- **Something is broken:** open a [problem report](https://github.com/WizenPainter/ugot/issues/new/choose). Say which system and which mail provider you use, and what you did. Please leave out addresses, message text and passwords, and look over any picture before you add it.
- **An idea or a question:** start a [discussion](https://github.com/WizenPainter/ugot/discussions).
- **A security problem:** report it privately, as [SECURITY.md](SECURITY.md) says. Not in an issue.
- **A sentence that sounds wrong in your language:** the texts are in [crates/core/lang](crates/core/lang/README.md). English is the key, your language is the value. Correcting one line is a good first change.

## With code

- **Fixes:** send a pull request.
- **Features:** please open a discussion first, so that nobody writes something for nothing. Ugot stays small on purpose.

The [README](README.md) says what each system needs for building. On a Mac:

    ./check.sh run -- --demo        # Ugot with made-up mail, without an account
    ./check.sh test                 # the tests of the app
    CARGO_TARGET_DIR=target/mail cargo test -p ugot-mail -p ugot-core     # needs node
    CARGO_TARGET_DIR=target/ai cargo test -p ugot-ai -p ugot-mcp

Start with `--demo`: nothing you do there touches a real mailbox.

What a change needs:

- One change per pull request, with a sentence on why.
- A test that fails without it, when it fixes something.
- New text needs its translations, as [crates/core/lang](crates/core/lang/README.md) explains. If you do not speak a language, say so in the pull request.
- Mail in tests and pictures is invented: no real people, no real addresses. Use `example.com`.

Three things do not change: no AI can send mail, a message makes no request while its images are hidden, and Ugot does not count what people do.

You may use AI tools. Read and try what they wrote before you send it, and say that you used them.

By sending a change you agree that it is published under the [AGPL-3.0](LICENSE), like the rest of Ugot.
