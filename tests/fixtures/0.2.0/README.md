Config folders as clipt9n 0.2.0 and earlier leave them, and what 0.2.0 sent from each.

- `<case>/` is a complete config folder. The API key is read from `CLIPT9N_FIXTURE_KEY`, so no
  keychain is involved.
- `requests/<case>.txt` holds the system prompt and the text 0.2.0 sent for the Replace shortcut
  and for the digits 1 to 8. The files were recorded with the 0.2.0 code and stay as they are:
  they are what `src/app/golden_tests.rs` compares today's requests with.
