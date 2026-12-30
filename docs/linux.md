# BetterLetter on Linux

Tried on Fedora 45 with KDE Plasma on Wayland, x86_64. `x` is done and tried in the running app, `~` is there but not tried
in full, a blank is missing and hidden in the app.

- [x] The same frame, bar and buttons on every window, those of GTK (original design, print dialog) included; light and dark
- [x] Its icon in the taskbar and in Alt+Tab once `scripts/install-linux.sh` has run (asked of KWin)
- [x] The whole main window, menus behind the button above the mailboxes, shortcuts with Ctrl
- [x] Passwords in the Secret Service (tried against KWallet)
- [x] The design of a message inside the conversation (WebKitGTK offscreen, light and dark, `cid:` pictures, links, selection)
- [x] The original design of a message, the print dialog, PDF (WebKitGTK, in a window of its own); nothing was put on real
      paper yet
- [x] System notifications over D-Bus (app icon via `desktop-entry`, sender initials avatar, subject markup, actions,
      dismissing when read)
- [x] Mail links and `.eml` files, also when the app already runs; choosing the default mail app
- [x] Unread count on the taskbar (the Unity launcher signal)
- [x] 24-hour time and the order of dates from the locale
- [~] Open with: the list is tried, starting the chosen program is not
- [~] Sounds through `pw-play` or `paplay`
- [~] Accent color and reduced motion of the desktop, followed while the app runs
- [~] Asking for attention; on Wayland a second start cannot put the window in front by itself
- [~] GNOME, X11, other distributions, aarch64
- [~] Packages (deb, rpm) for x86_64 and aarch64, made by `scripts/package-linux.sh`
- [ ] Updating itself (host package upgrades via `dnf`/`apt` work; built-in self-updater is macOS-only); Flatpak
- [ ] S/MIME, spell checking, the address book of the system, sharing, Quick Look, window tabs, date detection
- [ ] Formatted text through the clipboard, saving as RTF
