# Select and replace: what only a person can check

Draft for `TESTING.md` and `README.md`, to be moved there with step 6 of
[the plan](../plans/2026-12-24-native-selection.md). The short script in §9 of the plan comes first; these rows go further.

Before each row: put `Guten Morgen` into the app and copy something formatted from a web page. "Replace" is
`Cmd+Option+U` (`Super+Alt+U` on Windows and Linux), "Translate" is `Cmd+Option+Y` (`Super+Alt+Y`).
If a row fails, repeat it with `--selection=copy` and send the log lines of both tries.

## macOS

| # | Do | Expect |
|---|---|---|
| 1 | Read the log of the CI job `test (macOS)`, step "select and replace in TextEdit" | `TEXTEDIT: RAN…`, and what it says about `Cmd+Z`. `TEXTEDIT: SKIPPED, no Accessibility permission` means that rows 1 to 10 are the only evidence |
| 2 | Copy a file in Finder. In a Gmail draft in Safari, select text with an inline picture, Replace | The picture stays, `Result copied` |
| 3 | Start Chrome fresh, Replace in a text box, twice | Replaced both times, also the first time |
| 4 | Word, Pages and a heavy page in Safari: Replace five times each | Never a wrong `The window or the selection changed`, `Check the replaced text`, or text inserted twice |
| 5 | Notes, and an RTF document in TextEdit: select text with a picture, Replace | The picture stays, `Result copied` |
| 6 | Turn the Accessibility permission off while clipt9n runs, press both shortcuts | The message names the permission |
| 7 | Password fields in System Settings, Safari and Chrome, both shortcuts | Nothing is read or sent |
| 8 | Replace in TextEdit; run `kill -STOP <pid of TextEdit>` while the request runs, later `kill -CONT <pid>` | Note how long clipt9n freezes (at most a few seconds). The text appears at most once |
| 9 | Copy formatted text in Safari, Chrome and Firefox in turn; each time Translate a selection in Slack or VS Code, then paste into Pages | The formatting is unchanged |
| 10 | Terminal and iTerm2: select text, Replace | `Result copied`, nothing is typed |
| 11 | Obsidian or overleaf.com: put the caret in a line, select nothing, Replace | `No selected text read`, the line stays as it is |
| 12 | Windows App (Remote Desktop) or a virtual machine: select text inside, Replace | `Result copied`, nothing is typed |

## Windows

| # | Do | Expect |
|---|---|---|
| 1 | Run `conhost.exe cmd`, in it `ping -t localhost`, mark nothing, press both shortcuts. Again in Windows Terminal, and with `vim` in WSL | The ping goes on, `vim` gets no key |
| 2 | Copy formatted text in Chrome. In new Outlook, new Teams and WhatsApp: Translate, then Replace a selection. Paste into Word | Translated and replaced; the formatted text is still on the clipboard after Translate |
| 3 | Notepad: select one of several lines with Shift+Down, Replace. Then `Ctrl+Z`. Again with `Ctrl+A` | The next line stays a line of its own; undo restores the text |
| 4 | WordPad or another RichEdit app, Replace: `Ctrl+A`; a selection with a picture; one with a table; one with a link | Replaced; `Result copied` for the picture and the table; the link's address isn't inserted as text |
| 5 | Word, a WPF app and a Windows 11 app: Replace five times each | Never a wrong `The window or the selection changed` |
| 6 | Copy formatted text in Firefox, Translate a selection elsewhere, paste into Word | The formatting is there, also on the first try |
| 7 | Remote Desktop: Replace a selection in remote Word, and click into a remote terminal with a running command while waiting | The command goes on, `Result copied` |
| 8 | MobaXterm: press both shortcuts while a command runs | The command goes on |
| 9 | An app run as administrator: both shortcuts | The message says that the app runs as administrator |
| 10 | Password fields in the sign-in page of a browser and in a classic dialog | Nothing is read or sent |
| 11 | Read the log of the CI job `test (Windows)` | `WINDOWS: RAN` and `WINDOWS: RAN the console`; both `ui_automation_…` tests are `ok` |
| 12 | Obsidian or overleaf.com in Chrome: put the caret in a line, select nothing, Replace | Known limit: the translated line is inserted at the caret. One `Ctrl+Z` removes it |
| 13 | A dialog with a one-line field (Save as): select the name, Replace with an action that answers in several lines | `The result has several lines, but this field takes only one.` The name stays |

## Linux

| # | Do | Expect |
|---|---|---|
| 1 | A Wayland session: copy a file in the file manager, press both shortcuts, paste the file | The message asks for an X11 session, and the file is pasted |
| 2 | Remmina or a virtual machine: select text inside, Replace | `Result copied`, nothing is typed |

## For the README

- On Windows, some web editors (Obsidian, Overleaf) copy the whole line when nothing is selected, and clipt9n can't tell. Replace
  then inserts the translation at the caret; one undo removes it.
- Editors with a built-in terminal, remote desktops and virtual machines: on Windows and Linux the result is copied, not
  pasted. On macOS that is so for terminals, remote desktops and virtual machines.
