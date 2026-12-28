# Offline test documents

- `catalog.json` and `catalog.pub` come from an ephemeral Registry demo build of the eight actual Birchpad 0.9.7 installers and archives. The test clock is 1800000001 UTC seconds. Hub has no published installers in this snapshot. The URLs point to real GitHub assets. Tests use local data and simulated execution.
- `hub.json` and `hub.pub` are Birch Kit's OpenJDK test pair. The test clock is 1700000001. The demo full package is the three bytes `abc`.

These public keys and timestamps are only used by tests and the debug demonstration. Never configure them as release keys. Production signing is outside this repository.
