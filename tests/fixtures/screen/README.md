# Pages for reading text from the screen

`pages/` holds 69 small pages: dialogs, chats, tables, articles, menus, settings and the like, in English, German,
Turkish, Japanese and a few languages that the recording computer can't read. They were written by hand for clipt9n by
Claude in December 2026. All text is invented and nothing was copied from a source. They have the licence of the
repository. A page names its font and contains none: Liberation, DejaVu, Inter, Carlito, Caladea, JetBrains Mono,
Nimbus Sans, C059 and Noto Sans CJK.

| Folder | What |
|---|---|
| `pages/` | the pages |
| `words/` | what Tesseract 5.3.4 (`eng`, `deu`, `tur`, `jpn`) answered to every look at their pictures, at 1x and 2x: quality (`G`ood, `D`oubtful, `B`ad), left, top, right, bottom, word; and how many letters no word covered |
| `text/` | what clipt9n makes of it: the notes in brackets, then the text. Checked by eye. Mistakes that are known stay in these files, so that every change is seen |
| `pictures/` | nine of the pictures in grey at 1x, for tests that need the pixels: `picture.rs`, and the text recognisers of macOS and Windows. Fonts: Liberation Sans, Liberation Serif, Inter and Noto Sans CJK, all under the SIL Open Font License |

The tests in `src/screen_text` use them.

`scripts/record-screen-fixtures.sh` makes `words/`, `text/` and `pictures/` again. Read the difference before you commit it.
