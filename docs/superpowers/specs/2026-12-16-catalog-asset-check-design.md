# Catalogue check: whether the server has the bundle of every furni an offer sells

## Intent

Catalogue assets are fixed by hand today. An offer whose furni has no bundle on the server shows no icon in the
catalogue and the furni itself is invisible, and the only way to find out is to open the client and look.

`catalog_health` (407 lines) validates the database and nothing else: pages, offers, `items_base` ids, currencies,
song references. A catalogue whose files are missing is "healthy" to it. Closing that gap is what this change is for.

## Goals

- For every offer of the normal catalogue, for each furni id it sells: say whether the server has that furni's bundle.
- Report it where the other problems already are, the health list of the Catalog Manager, and make each line
  actionable: which page, which offer, which furni, which file was looked for.
- When the files cannot be listed (no SSH, folder absent), say so, and still answer every database question.

## Non-goals

- `items_base` rows no offer sells. A furni a player already holds is invisible too without its bundle, but it is not
  the catalogue's health, it would drown the real problems on a hotel with many custom furni, and it is a check of its
  own if it is ever wanted.
- Bundles no offer uses (orphans).
- Warning while importing, in `furni_import` or `asset_sync`. Prevention is worth having, later; it says nothing about
  what is broken in the hotel today.
- A page's `icon_image`: it is a number the client maps onto its own icons, not a file. A different problem.

## Anti-goals

What would make this a failure even if it works:

- A second rule for finding a furni's bundle, living next to `furni_import`'s and drifting from it. Two rules that
  disagree are worse than no check: the check would report files that are there and miss files that are not.
- A check so noisy that it stops being run.
- Making the health check need the server: the database answers must keep coming when the file listing fails.

## Constraints

- **Maintainability.** No new subsystem. The plugin system was attempted over eight pull requests (#23, #27-#33) and
  closed for being too much to maintain; anything that adds a surface of its own starts rejected.
- **`Kind` mirrors the emulator.** Every code in it today is Polaris' own catalogue check code (`OFFER_PAGE_MISSING`,
  `PAGE_CYCLE`). The new one does not come from Polaris, so it belongs to a group that says so, or in a year nobody
  knows whose codes are whose.
- **Texts.** CI runs `i18n_keys.py --check`, so every new `t()` / `tf()` string needs its key in `keys.json` and a
  translation in all eight language files.
- **Golden files.** What the installer sends is pinned byte for byte, so the listing script needs one.

## Approaches

- **A, chosen: extend `catalog_health` with codes of the Manager's own.** Reuses `load_catalog`, `check` and the view
  that already shows problems: no new interface. It is also where you already go when the catalogue misbehaves. The
  price is the mixing of codes, paid by declaring the group.
- **B: a separate "catalogue assets" check.** Leaves the emulator's contract alone and could also report orphan
  bundles. Rejected: another place in the interface to maintain, for a question that belongs to the same page.
- **C: warn during the import.** Prevents instead of curing, but says nothing about what is already broken, which is
  the problem at hand. Not rejected for ever, just not first.

## The design

**Finding the bundle.** `furni_import::bundle_name` maps an `items_base.item_name` to its bundle name (the classname
before `*`), and `read_bundle_in` already encodes the precedence: `<name>.hab`, then the name in lower case, then
`<name>.nitro` the same way. The check reuses those; it does not restate the rule. A furni counts as present when any
of those names is in the furniture folder.

**Listing the files.** One script in the house pattern (`find <folder> -maxdepth 1 -type f -printf '%f\n'`, as
`asset_sync`, `catalog_admin` and `client_config` do), over the furniture folder the gamedata layout gives, with a
golden file.

**Shape of the code.** `check` keeps its signature and its SQL-only promise. The file part is a function of its own
that takes the offers, the `items_base` names and the listing, and returns `Problem`s; the listing is read by a thin
async function beside it. The view calls the two in sequence, and a failure of the listing becomes a "not checked"
state, never an error that swallows the database problems.

**What the user sees.** One more group in the health list: the offer, its page, the furni id, and the bundle name that
was looked for, so the fix is to put that file in the furniture folder or to take the furni off the offer.

**Tests.** The matching is a pure function: given a file list, offers and names, which problems come out. Unit tests
for the cases that matter, the upper and lower case pair, `.hab` winning over `.nitro`, a colour variant resolving to
its base bundle, an offer selling several furni of which one is missing. A golden file for the script.

## Left to the builder

- The code string and the group's name, and where the group sits in the health list.
- The wording of the problem and of the "could not be checked" state, in English, then the eight translations.
- Whether the furniture folder comes from the gamedata layout per server or is asked for once per check.
