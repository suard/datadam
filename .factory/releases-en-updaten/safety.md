# Safety rules for everyone on this task

- Never push, no tags on the real repo, no releases, no calls that change anything on GitHub. The repo moves to `suard` later; that is the human's job.
- Never create the production signing key. Tests use throwaway keys made at test time; no private key is ever committed.
- Leave the human's real things alone: `/Applications`, the real Datadam config (it holds real connections), the login keychain, keychain search list and trust settings. Use temporary HOME/config paths, temporary app copies, and a separate temporary keychain. If a check cannot be done without touching those, do not do it: write down the exact steps for the human.
- Automated tests never use the internet: serve releases from a local test server.
- Stop only processes you started, by process id.
