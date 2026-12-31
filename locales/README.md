English is built in and needs no file.

To add a language, create `<name>.json` here, for example `turkish.json`:

    {"Go Back": "Geri Dön", "Access Denied": "Erişim Engellendi"}

Keys are the English texts used in `templates/` and in `t("...")` calls. Texts
without a translation stay English. Rebuild, then choose the language in
Administration > Preferences.
