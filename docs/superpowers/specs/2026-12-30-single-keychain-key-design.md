# One keychain key for all saved passwords

Status: approved by the human on 2026-12-30. Decisions marked **(call)** were the writer's
proposal, and were shown as such.

## Why

macOS ties a keychain item to the exact build that made it, because Datadam has no Apple
Developer ID. After every update each saved password is therefore asked for separately: ten
connections, ten times the keychain password. The human wants one question per update.

## Goals

- After an update macOS asks for the keychain password **once**, whatever the number of saved
  connections, provided the human chooses *Always Allow*. Until a password from before this change
  has been used once, it still adds its own question.
- Saved passwords are as private as now against someone who has only the files or a backup.
- Existing saved passwords move over without being typed again.
- A failure never loses a password silently: Datadam says so and asks for it.

## Non-goals

- Zero questions. A Developer ID should give that; this design does not stand in its way.
- Windows and Linux: they do not have this problem and keep `KeyringStore` as it is.
- A master password, syncing or exporting passwords.

## Anti-goals

- Never make the item readable for every program, never write a password as plain text (not in a
  file, a log or an error), and never ask for the Mac password in a window of our own.

## Approaches

| Way | For | Against |
|---|---|---|
| **A. One key in the keychain, passwords encrypted in a file** (picked by the human: "a single key") | One question. The keychain item is written once and then never changed. | Our own encryption code. One approval opens all passwords. |
| B. All passwords together in one keychain item | No encryption of our own. | The item is rewritten at every change; replacing it can lose everything halfway; two running Datadams overwrite each other. |
| C. Apple Developer ID | The real solution; also no warning at the first start. | $99 a year. The human chose not to, for now. Expected to work, not tested. |

## Facts this rests on

Measured on 2026-12-30 with two ad hoc signed builds of a small program, in a temporary keychain
of format 512 (the format of the human's login keychain), with questions switched off so that a
question shows as an error:

| What another build does with an item | Result |
|---|---|
| Look it up without its password | allowed |
| Read the password | asks |
| Remove it with `SecItemDelete` (what the `keyring` crate uses) | asks |
| Remove it with `SecKeychainItemDelete` | **allowed, no question** |

Not measured: the number of windows on a real screen. Only the human can check that (see Checks).

## Design

### What is stored

**In the login keychain:** one item, service `dev.datadam.datadam`, account `passwords-key`: 32
random bytes from `ring`'s `SystemRandom`, with a random key id beside it, as
text. The id is not secret.

**On disk:** `passwords.json` next to `connections.json`, written with `private_file::write`
(owner only, atomic, synced):

```json
{ "version": 1, "key_id": "<id>", "incomplete": false,
  "passwords": { "<connection id>": { "nonce": "<base64>", "data": "<base64>" } } }
```

One file belongs to one key: `key_id` says which. `incomplete` means that an earlier file was lost,
so a missing entry may be a lost password. An entry can be `null`: the password was removed, so
nothing is saved, and it is not lost. An account that has no password gets an ordinary entry with an
empty text.

Each password is encrypted by itself with AES-256-GCM from `ring` **(call)**, with a new random
12-byte nonce at every write. The additional data is the text
`datadam-password-v1:<connection id>`, so an entry copied to another connection does not open.
Someone with the file still sees how many passwords there are, for which connection ids, and how
long each one is **(call: accepted)**.

### Where it lives in the code

The calls of the port `SecretStore` stay the same; `SecretError` gets one new case, `Lost`. The app
needs the small changes under "What the app does".
A new adapter in `datadam-infra` implements it, with three things handed to it: the file's path,
where the key is kept, and the store with the old items. The last two can be replaced in tests.
`main.rs` picks the new adapter on macOS and `KeyringStore` elsewhere.

Removing without a question needs `security-framework` as a direct macOS dependency. It is
already in `Cargo.lock` through `keyring`. The item must be looked up **without** reading its
password, and the result checked by looking again, because the crate's `delete` hides errors.

### Reading a password

1. Look whether there is an old item `connection-<id>` (asks nothing). If so, **it wins**, also over
   an entry in the file: read it (asks), encrypt it into the file, and check it. Then remove the old
   item (asks nothing). If moving fails, still use the password and keep the old item; the next time
   tries again.
2. Otherwise the entry in the file: get the key, decrypt, done.
3. Neither: normally "no saved password", as now. But if the file is `incomplete`, or there is no
   file while the key exists, the answer is `Lost`. A `null` entry always means "no saved
   password", so Datadam asks.

The old item wins **(call)** because an old item beside an entry normally means that someone went
back to 0.3.0 and saved a newer password there.

"Check it" means: a key that was just made is read back from the keychain, the file is read back
and decrypted, and the file and its folder are synced to disk. Only then may an old item go.

Passwords move one at a time, when a connection is first used **(call)**. Moving all at once would
give a row of questions about connections the human may not be using.

### Saving and removing

- **Save:** write the entry, then remove an old item if there is one. If that removal fails, report
  that the password was not saved, because the old item would win.
- **Remove** (connection deleted or *Save password* turned off): remove the entry, then the old
  item, which can be newer. So stopping halfway leaves the newest password, never an older one.
  In an `incomplete` file the entry becomes `null`. Never needs the key, so never asks. If one step
  fails, still do the other, and report it as now.
- **The latest request wins.** A save or move that waited for a question looks, under the lock,
  whether the same connection was saved or removed in the meantime, and then writes nothing. So a
  deleted connection's password cannot come back.
- **An empty password** is saved like any other, so Datadam does not ask again. An empty answer to
  the question is saved only when the server accepts it, and only when nothing was saved or the
  password was lost. After a refusal or another error a real password may still be there.

### The key

- Read only when it is first needed, not at start, and then kept in memory until Datadam quits. If
  the file has another `key_id` than the key in memory, the key is read again.
- Connections that are opened at the same time wait for the same question and share its answer.
  After a refusal the next attempt asks again.
- Made at the first save or move, only when the keychain says for certain that there is no key, or
  when the item was read and is malformed. Locked, refused or any other error never leads to a new
  key, and neither does one entry that does not open: a new key would make all others useless.

### When something is wrong

| Situation | What happens |
|---|---|
| Question refused, keychain locked | As now: Datadam asks for the database password, for this session only. |
| Key gone, malformed or not the file's key; an entry does not open; file damaged | Reading gives `Lost`: Datadam asks for the password and says "The saved password can't be opened anymore; save it again in the connection's settings". |
| Then a password is saved | One bad entry: only that entry is replaced. Bad key or damaged file: the file becomes `passwords-unreadable.json`, replacing an earlier one, and a new `incomplete` file starts, with a new key only if the rule above allows it. |
| A password is removed while the file is damaged | The old item goes, the file stays, and the failure is reported. |
| File written by a newer Datadam | Never changed or renamed. Reading asks for the password; saving and removing report that a newer Datadam wrote it. |
| Two Datadams at once | A lock file is held around every change of the file and around making the key; the holder reads the file again first. It is not held while waiting for a question, except in the rare case that another build made the key a moment before. |

### What the app does

- After `Lost` the app treats the password as not saved: the field no longer says "Saved in
  keychain", and pressing Save in the settings stores the password typed for this session.
- If several connections need a password at once, the open question stays. The others become
  disconnected, with a line in the log, and ask when the human connects again **(call)**. Today a
  later question replaces the earlier one.

### Texts

- README: "once for each saved password" becomes once per update, with *Always Allow* named. It
  says where the encrypted file is and that the key is in the keychain.
- The update strip: "After an update macOS may ask for your keychain password once."
- Release notes of the version that brings this: "This time macOS still asks once for each saved
  password, when you first use it. After that, once per update."

## What the human gives up

- *Always Allow* now opens all saved passwords, not one.
- If the key is lost, all saved passwords must be typed again.
- After moving, version 0.3.0 and older no longer find the password: going back means typing it
  again. Updating afterwards works, and takes over the newer password. Leaving the old items would
  avoid that, but leaves outdated copies behind **(call)**.
- Developer builds (`cargo run`) share the key and also ask once for each new build.

## Checks

- Automatic, in temporary folders with a fake key store: round trip; new nonce at each save; entry
  moved to another id; changed byte; each row of the table above; moving, and moving interrupted
  after each step; parallel reads ask once; a removal during a question; a lost file never
  gives an empty password; back to 0.3.0 and forward; two stores on one file lose nothing; no
  password in the file or in an error.
- With the real macOS calls: only in a temporary keychain, never the login keychain. It covers
  removing an item of another build without a question.
- By the human, because only a real update shows it: with two saved connections, install the
  version that brings this and connect both (one question for each), then the one after it (one in
  total).

## Left to the builder

Names, module layout, how the shared question is built, and the exact text in logs.
