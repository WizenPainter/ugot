# Translating Ugot

One JSON file for each language. The key is the English text from the source, the value is what the app shows. A text that is missing stays English. `es.json` is neutral Latin American Spanish, and `es-ES.json` only holds what is said otherwise in Spain.

- **Placeholders** such as `{name}` and `{n}` stay as they are, in any order. `{}` takes the next value; to change the order, write `{0}`, `{1}` instead, counted from 0 in the English text. `{{` and `}}` are real braces.
- **A list** of two forms, for one and for more, when the English depends on a number: `["{n} mensaje", "{n} mensajes"]`. Chinese, Japanese and Korean have one form, so a plain text will do.
- **`||` and what follows** is a note for you and is not shown. Leave it out of the value.
- **A space at the start** means that the text follows another one. Keep it, except in Chinese and Japanese.
- **`%-d %b`** and the like are dates, in the letters of [chrono](https://docs.rs/chrono/latest/chrono/format/strftime/index.html). Put them in the order of your language: `%-d. %b`, `%-m月%-d日`. Days and months are named by themselves.
- **Examples of times to type**, such as "tomorrow 9, fri 14:00, in 3 hours", have to be ones that the app understands: see `crates/app/src/when/words.rs`.
- **Search words** such as `from:name`, `is:vip` and `has:attachment` stay English, and so do product names, commands and key names.

Write as a good mail app in your language does: short, plain, calm and friendly. Use the words that people know from Gmail, Outlook and Apple Mail there. No jokes, no exclamation marks that the English does not have.

Then run `cargo test -p ugot-core --test lang`, which finds texts that are missing, left over or have other placeholders. `UGOT_TEST_LANG=fr` starts the demo in a language.
