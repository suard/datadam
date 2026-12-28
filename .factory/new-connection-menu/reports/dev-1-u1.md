# TICKET-1: New connection submenu with icons (dev-1, blueprint 1a7fd1d-dirty)

Head: `0dd3a2a445b83ed9fd462e0533f283ab7f39da34` on `factory/new-connection-menu/u1`, one commit on main `77057a2`. Not pushed.

## What changed

- **File menu:** "New connection ▸" and Quit. The submenu lists `DriverKind::ALL`, each with its icon.
- **The + in the navigator** opens the same list directly.
- **Icon:** `ui/driver_icon.rs`, letters on a 24x18 rounded tile, drawn with iced. My is teal, Ma is berry, Pg is ochre.
  Used in both menus, the navigator (type name now a tooltip), the welcome buttons and the type buttons in the form.
- **Submenu:** `Item::Submenu(label, Menu)` works in any menu. Which one is open is in `OpenMenu.submenu`, decided in
  `App::update`. `focus::menu` handles the keys.
- **Quit question:** drawn above menus as well, and Escape answers it before it closes a menu.
- README (keys, navigator) and ARCHITECTURE (adding a driver needs an icon) are updated.

## Evidence per requirement

| Requirement | Test in `tests/new_connection_app.rs`, unless named otherwise |
|---|---|
| One line, submenu with all types, opens the right form | `the_file_menu_offers_every_type_in_a_submenu` (by hover) |
| + opens the list directly | `the_plus_opens_the_list_of_types` |
| Opens on click, Enter, Right | `a_click_opens_the_submenu_too`, `the_keyboard_opens_the_submenu_and_chooses` |
| Left closes only the submenu | `left_closes_only_the_submenu_and_goes_back_to_its_entry` |
| Escape or a click next to it closes everything | `escape_closes_the_whole_menu`, `a_click_next_to_the_submenu_closes_everything` |
| Passing over Quit keeps it open | `passing_over_quit_keeps_the_submenu_open` |
| Inside the window, to the left at the right edge | `the_submenu_stays_inside_the_window` (five places, 1280x800 and 800x500) |
| Icon instead of the type name | `the_navigator_shows_the_type_as_an_icon`; the tooltip only in pictures 04 |
| Icons on the welcome buttons and in the form | pictures 05 and 06 |
| Letters and colours differ, readable | `every_type_has_its_own_readable_icon` (white on the tile at least 4.5) |
| Quit question on top of an open submenu | `quit_app.rs`: `the_question_to_quit_is_above_an_open_submenu` |

## Checks, on the committed state

- `cargo test --workspace`: 603 passed, 0 failed, and `quit_hook` passed. Clippy: no warnings in our code. fmt: clean.
- Before the change 12 of the 13 tests in `new_connection_app.rs` failed; the + test passed, as that list existed.
  The quit test and the icon test were written together with the code, so I did not see those fail.
- Once with animations on, not committed: all submenu tests pass. `the_dialog_switches_to_postgres` fails then, because
  it clicks a form that is still sliding in; that is why this file turns animations off.

## Pictures, in `../look/`

Light and dark, 3x, cropped from a 1280x800 window; made with the headless renderer and made-up connections.
I looked at all 14.

| File | Shows |
|---|---|
| `01-file-menu` | Submenu open, mouse on MariaDB |
| `02-plus-menu` | The + menu |
| `03-navigator`, `04-navigator-tooltip` | Navigator, and the tooltip |
| `05-welcome` | Welcome buttons |
| `06-form` | Form |
| `07-file-menu-keyboard` | Submenu opened with the keyboard |

Corrected after looking: Pg was indigo and disappeared on the blue buttons; the PostgreSQL button in the form was
squeezed, so the type buttons have slightly less padding.

The log line in 06 about Cmd+Q comes from the test setup, which is not on the main thread.

## Choices for the human or the reviewer

1. The welcome buttons say "New MySQL connection": the icon took the place of the "+".
2. The icon is before the name in the navigator, so that the icons line up; the type name was after it.
3. In all popup menus Left and Right no longer move the focus up and down, because they now open and close submenus.
   The README never promised it; Up, Down and Tab are unchanged.

## Not done

- Not tried in the real app, nor built on Linux.
- Seen, not changed: in a narrow navigator (about 219 px, at a window of 1000) a long connection name wraps and runs into
  the row below. The name could already wrap on main, next to a type name that is wider than the icon; I did not render main.

# Round 2

Head: `7bfa3a94caee941b9ba2b5c797119187577ed3bc`, two new commits on `0dd3a2a`. Not pushed.

- **S1** (`b3da236`): a connection name stays on one line and is cut off at the end of its row. The mark for read only or
  cautious is before the name. "Not done" in round 1 was wrong: I assumed main was no better, without rendering it.
  Test: `a_long_name_stays_on_its_row_and_keeps_the_mark_visible`, with three names, the three modes, and windows of
  1280x800 and 800x500. It failed before the fix on `orders@db-eu.example.org`.
- **N1** (`7bfa3a9`): while a submenu is open, no entry of the menu it belongs to shows a focus ring. After Left the ring is
  back. Test: `only_the_submenu_shows_the_focus_while_it_is_open`, which looks at the pixels; it failed before the fix.
- **No tooltip with the full name.** iced does not tell whether a text was cut off. A tooltip on every name would also show
  up for names that fit, which is a visible change nobody asked for; only for cut-off names means measuring the text
  ourselves. A cut-off name can be read by making the navigator wider, or with Edit….

## Checks, on the committed head

- `cargo test --workspace`: 605 passed, 0 failed, and `quit_hook` passed. Clippy: no warnings in our code. fmt: clean.
- `b3da236` was not tested on its own, only together with `7bfa3a9`.
- Not tried in the real app, nor built on Linux.

## Pictures

- New: `08-long-names-light.png` and `08-long-names-dark.png`.
- Rendered again: 01, 02, 03, 04 and 07, because the navigator is in them. What changed is the place of the mark.
- 05 and 06 came out byte for byte the same.
- I looked at 03 light, 04 dark, 07 dark and both of 08; the others are the same views in the other theme, or 01 and 02.

Round 3: 86c162c1bb745f3828c9ff053320f7dbc55b9be2
