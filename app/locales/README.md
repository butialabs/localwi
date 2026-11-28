# Translations

Add another language with a JSON file; no new build is needed. A file with a built-in
language's code is laid over it, so `usr\locales\pt-BR.json` with a few entries corrects just
those texts.

At start, Localwi writes `usr\locales\en-US.json` with every translatable text and its English
value. Use it as the base:

1. Copy it to a file named after the language code, such as `pt-BR.json`. Set `code` and `name`
   and translate the values, leaving the keys alone:

```json
{
  "code": "pt-BR",
  "name": "Português (Brasil)",
  "strings": {
    "Preferences": "Preferências",
    "Start all": "Iniciar tudo"
  }
}
```

2. Save it in `usr\locales` (in Localwi's data folder) or in a `locales` folder next to
   `localwi.exe`.
3. Pick the language in Preferences > Language and save.

Keys are the English text exactly as shown. Missing entries stay in English, so a partial file
works. A name in braces, as in `Port {port} is in use.`, is a value Localwi fills in: keep it as
it is and put it where the sentence needs it.

For a built-in language, `cargo test` checks that it has every text of `en-US.json` (made from
the source with `LOCALWI_UPDATE_LOCALE=1 cargo test base_locale`) with the same names in braces.
