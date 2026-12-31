# Fill in a connection from a database URL

Status: approved and built.

## Why

Someone who adds a connection often has a database URL already. Copying its
parts to the fields one by one is slow. One action should fill in the dialog.

## What the user gets

```
New connection                               [Paste URL]
Type      MySQL  MariaDB [PostgreSQL]
Name      |
Host      db.example.com                      Port 5433
...
✔ Filled in from the clipboard
```

There are three ways to the same result:

1. **The button "Paste URL"**, small, at the top right of the dialog. It is grey
   when the clipboard has no text.
2. **Ctrl+V (Cmd+V on macOS) while no text field has the focus.** The same action
   as the button.
3. **Pasting a URL in a text field**, except Password. A hidden feature: nothing in
   the dialog mentions it. The dialog opens with the focus in Name, so opening it
   and pasting is enough. The field itself keeps the text it had.

Nothing is tested or saved by itself: the user checks the fields first.

When the text is not recognized:

- The button and the key say why in the status line at the bottom, and change no
  field, such as "No database URL on the clipboard". For a known database that
  Datadam does not support, it names that type.
- A paste in a field is a normal paste, without a message. But a text with a
  password in it does not go in a field, because those are saved in a file: the
  status line says so.

The dialog for an existing connection has all of this too.

## What is recognized

Two levels, because a paste in a field must never surprise:

- **In a field:** only text with a scheme we know, such as `postgres://`. A
  `DATABASE_URL=` before it is fine.
- **Button and key:** also the forms without a scheme.

| Form | Example |
|---|---|
| URL | `postgres://`, `postgresql://`, `mysql://`, `mariadb://`, in any case |
| With a driver | `jdbc:postgresql://`, `postgresql+psycopg2://`, `mysql2://` |
| Line of an `.env` file | `export DATABASE_URL="..."`, quotes, spaces around it |
| Login in the parameters | `jdbc:mysql://host/db?user=app&password=x` |
| Key and value (libpq) | `host=db user=app dbname=shop` |
| Go | `app:x@tcp(db:3306)/shop` |
| No scheme | `app:x@db:5432/shop` |

- Percent-encoding is decoded. A `%` that is not valid encoding stays as it is.
- IPv6 addresses between brackets work.
- Parameters we do not know are ignored, but not those about TLS.

**A URL gives exactly what it says, or Datadam says what it did not understand.**
There is never a silent guess about the server, the password or TLS:

- The address ends at the first `/`, `?` or `#`, and only what is in it decides
  about the host. White space ends the URL, so a comment is not read.
- A password can have a raw `@`, `:`, `/`, `#` or `?` when the text can be read in one
  way only. `app:p/ss@db` is fine. `app:12/x@db` is refused, because the host can
  also be `app` with port 12.
- Refused, each with its own text: no host or a socket, more than one host, a port
  inside `host=`, the same part twice with two values, settings with `;` between
  them, more than one URL on the clipboard, and a template such as `${HOST}`.

## What it does to the fields

- **Type** follows the scheme. `mysql://` leaves MariaDB chosen, because MariaDB
  uses that scheme too. Without a scheme, port 5432 or 3306 decides; otherwise
  the type stays.
- **Port**: the default of the type when the URL has none.
- **User and database**: when the URL has none, they stay for the same host and are
  emptied for another one.
- **Password**: it belongs to a host, a port, a type of server and a user. When one of
  those changes and the URL has no password, the one from before is not used: not the
  one in the field, not that of this session and not the saved one. A test asks for
  it. Save takes the old one out of the keychain and turns off "Save password", so
  Datadam asks when it connects, also when the keychain can't be changed.
  `user:@host` says that the account has no password.
- **TLS**: on for every way to ask for it, and off for `disable` and the like. Also on
  for a setting that leaves it open (`prefer`, `allow`) or that Datadam does not
  understand, and the dialog says so. Of two settings the safe one counts. Without
  any setting it stays.
- **Accept invalid certificates** is never turned on, whatever the URL asks. It goes
  off for `verify-ca`, `verify-full` and the like.
- **Mode**: a new connection to another computer becomes Cautious, unless the user
  chose a mode. An existing one that is Normal becomes Cautious too, and the dialog
  says so. What the user chooses after that stays for that host. A URL with another
  host makes it Cautious again.
- **Name** stays.

What is emptied, turned off or chosen is in the status line, below "Filled in from
the clipboard".

## When the button is grey

Datadam checks the clipboard when the dialog opens, when the window gets the focus
again and after a copy in Datadam.

- **macOS**: asks only for the types on the clipboard, not for the contents. This
  should not cause the privacy warning, but Apple does not promise it.
- **Linux**: iced can only read the text. Datadam does that, keeps only whether
  there was any, and drops the text.
- If the check fails, the button stays enabled.

Pressing the button does read the text. If macOS asks for permission then, that
follows directly from what the user did.

## Security

A URL has a password. It is never in the log, in an error or in debug output.
Messages never repeat the text of the clipboard. The password goes to the masked
field, and from there works as if it was typed.

## Approaches

- **Button, key and hidden paste in fields (chosen by Tim).** Easy to find and fast,
  with little added to the dialog.
- **A field for the URL at the top.** Clear, but makes a tall form taller, needs
  masking, and has to stay equal to the other fields or not.
- **Offer a URL found on the clipboard.** Reads the clipboard without a request,
  which macOS can warn about.

## How it is built

- The parser is pure and goes in `datadam-core`, in `domain`, with its own tests.
  It returns only the parts that it found.
- `ConnectionDialog` puts those parts in the fields through the same functions as
  typing does (`set_driver`, `set_host`).
- In iced, `text_input::on_paste` gives the whole text of the field after the paste,
  not what was pasted. So it is only the sign to read the clipboard.
- The dialog's `focus::scope` handles the key when no text field took it.
- The check on macOS goes in `platform.rs`, with the `NSPasteboard` feature of
  `objc2-app-kit`, which is already a dependency.

## Tests

- The parser: a table with every form above, odd passwords, and text that must not
  be recognized.
- The dialog: the button, the key with and without focus in a field, a URL and
  normal text pasted in a field, and that Password takes a URL as it is.
- By hand on macOS: the grey button, and whether a warning comes.

## Not in this change

Undo of filling in, copying a connection as a URL, sockets, SSH tunnels, and
client certificates.
