"""Collects every English window text (the first argument of t("...") and tf("...")) in crates/app/src into
crates/app/assets/i18n/keys.json, and lists per language the keys its JSON file is missing.

    python source/tools/i18n_keys.py            # write keys.json, report what is missing
    python source/tools/i18n_keys.py --missing  # also write <lang>.missing.json with the untranslated keys
    python source/tools/i18n_keys.py --check    # change nothing; fail when keys.json or a language is behind the code
    python source/tools/i18n_keys.py --sort     # rewrite the language files sorted by key, without the texts the
                                                # window no longer has

--check is what the CI runs: without it a text added to the window but never collected into keys.json stays out of
every language file without anything failing, because the window's own test only checks the keys that keys.json names.

The language files are kept sorted by key, like keys.json, so that two branches adding texts insert in different
places instead of both appending at the tail, where git cannot merge them.
"""

import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.path.join(ROOT, "crates", "app", "src")
I18N = os.path.join(ROOT, "crates", "app", "assets", "i18n")
LANGUAGES = ["it", "fr", "de", "nl", "es", "pt", "tr", "fi"]

# t("..."), tf("...", ...) or n("...") (a text translated later through a variable): a Rust string literal with \" and
# \\ escapes; also raw strings.
CALL = re.compile(r'\b(?:t|tf|n)\(\s*(?:"((?:[^"\\]|\\.)*)"|r#?"(.*?)"#?)', re.S)


def unescape(text):
    out = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == "\\" and i + 1 < len(text):
            n = text[i + 1]
            if n == "n":
                out.append("\n")
            elif n == "t":
                out.append("\t")
            elif n in "\"\\'":
                out.append(n)
            elif n == "\n":
                # A line continuation: skip the newline and the indentation after it.
                i += 2
                while i < len(text) and text[i] in " \t":
                    i += 1
                continue
            elif n == "u":
                end = text.index("}", i)
                out.append(chr(int(text[i + 3:end], 16)))
                i = end + 1
                continue
            else:
                out.append(n)
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def collect():
    keys = set()
    for folder, _, files in os.walk(SOURCE):
        for name in files:
            if not name.endswith(".rs"):
                continue
            with open(os.path.join(folder, name), encoding="utf-8") as f:
                text = f.read()
            for match in CALL.finditer(text):
                value = unescape(match.group(1)) if match.group(1) is not None else match.group(2)
                if value.strip():
                    keys.add(value)
    return sorted(keys)


def language(lang):
    """The language's table, or an empty one when it has no file yet."""
    path = os.path.join(I18N, f"{lang}.json")
    if not os.path.exists(path):
        return {}
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def missing_of(lang, keys):
    table = language(lang)
    return [k for k in keys if not table.get(k)]


def write_language(lang, table):
    """Writes the language's table sorted by key, the way keys.json is written."""
    with open(os.path.join(I18N, f"{lang}.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump({k: table[k] for k in sorted(table)}, f, ensure_ascii=False, indent=2)
        f.write("\n")


def sort(keys):
    """Rewrites every language file sorted by key, without the texts the window no longer has."""
    known = set(keys)
    for lang in LANGUAGES:
        table = language(lang)
        kept = {k: v for k, v in table.items() if k in known}
        dropped = len(table) - len(kept)
        write_language(lang, kept)
        print(f"{lang}: {len(kept)} texts" + (f", {dropped} the window no longer has taken out" if dropped else ""))
    print("The texts taken out are in the git history, should a window text come back.")


def write(keys, also_missing):
    with open(os.path.join(I18N, "keys.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(keys, f, ensure_ascii=False, indent=2)
        f.write("\n")
    print(f"{len(keys)} texts")
    for lang in LANGUAGES:
        missing = missing_of(lang, keys)
        print(f"{lang}: {len(missing)} missing")
        if also_missing:
            with open(os.path.join(I18N, f"{lang}.missing.json"), "w", encoding="utf-8", newline="\n") as f:
                json.dump({k: "" for k in missing}, f, ensure_ascii=False, indent=2)
                f.write("\n")


def show(title, texts, limit=10):
    print(title)
    for text in texts[:limit]:
        print(f"    {json.dumps(text, ensure_ascii=False)}")
    if len(texts) > limit:
        print(f"    ... and {len(texts) - limit} more")


def check(keys):
    """Reports what is out of date and returns the exit code. Writes nothing."""
    path = os.path.join(I18N, "keys.json")
    with open(path, encoding="utf-8") as f:
        stored = json.load(f)
    uncollected = [k for k in keys if k not in stored]
    gone = [k for k in stored if k not in keys]
    print(f"{len(keys)} texts in the window, {len(stored)} in keys.json")
    if uncollected:
        show(f"  {len(uncollected)} text(s) of the window are not in keys.json, so no language is asked for them:", uncollected)
    if gone:
        show(f"  {len(gone)} text(s) of keys.json are no longer in the window:", gone)
    untranslated = {lang: missing_of(lang, keys) for lang in LANGUAGES}
    for lang, missing in untranslated.items():
        if missing:
            show(f"  {lang}: {len(missing)} text(s) without a translation:", missing)
    # Sorted by key and nothing the window lost: this is what keeps two branches from both appending at the tail.
    unsorted, stale = [], {}
    for lang in LANGUAGES:
        table = language(lang)
        if list(table) != sorted(table):
            unsorted.append(lang)
        left = [k for k in table if k not in set(keys)]
        if left:
            stale[lang] = left
    if unsorted:
        print(f"  not sorted by key: {', '.join(unsorted)}")
    for lang, left in stale.items():
        show(f"  {lang}: {len(left)} text(s) the window no longer has:", left)
    if not uncollected and not gone and not any(untranslated.values()) and not unsorted and not stale:
        print("  keys.json is up to date, every language has every text, and the files are sorted.")
        return 0
    if uncollected or gone or any(untranslated.values()):
        print("\nRun: python source/tools/i18n_keys.py --missing")
        print("It rewrites keys.json and writes <lang>.missing.json per language; fill those in, add them to")
        print("<lang>.json, and run it again (without --missing) until every language says 0 missing.")
    if unsorted or stale:
        print("\nRun: python source/tools/i18n_keys.py --sort")
        print("It rewrites the language files sorted by key, without the texts the window no longer has.")
    return 1


def main():
    keys = collect()
    if "--check" in sys.argv:
        return check(keys)
    if "--sort" in sys.argv:
        sort(keys)
        return 0
    write(keys, "--missing" in sys.argv)
    return 0


if __name__ == "__main__":
    sys.exit(main())
