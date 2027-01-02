# BetterLetter

A mail client for macOS and Linux that works with any address: iCloud, Outlook, Google, or your own domain. It is written in Rust with
[GPUI](https://www.gpui.rs), talks IMAP, POP and SMTP itself, and keeps your mail on your computer and nowhere else.

This is a beta. What works, compared line by line with Apple's Mail, is in [docs/apple-mail.md](docs/apple-mail.md); what the
app sends where is in [PRIVACY.md](PRIVACY.md).

## Adding an account

Type the address; the servers are found from it. What you sign in with depends on the provider:

| Provider | How to sign in |
| --- | --- |
| iCloud | An app-specific password from account.apple.com, under Sign-In and Security |
| Google | An app password (needs 2-Step Verification), or the browser when the build has a Google client ID |
| Outlook, Microsoft 365 | The browser only; the build or you provide an Entra application ID |
| Yahoo, Fastmail | An app password |
| Proton | Through Proton Mail Bridge |
| Any other domain | The password of the mailbox |

Passwords and tokens are kept in the login keychain, on Linux in the Secret Service (KWallet or GNOME Keyring).

## Building

You need Rust 1.95 or newer, and:

- on macOS, Xcode with its command line tools;
- on Linux, the headers of GTK 3, WebKitGTK 4.1 and xkbcommon: `gtk3-devel webkit2gtk4.1-devel libxkbcommon-x11-devel` on
  Fedora, `libgtk-3-dev libwebkit2gtk-4.1-dev libxkbcommon-x11-dev` on Debian and Ubuntu. The first two print, and show a
  message in its original design; everything else is drawn by the app itself.

```sh
cargo run                         # the app, with your real mail
cargo run --features demo         # sample accounts on servers inside the app, nothing real is touched
cargo test --workspace            # the tests; `ulimit -n 4096` first, they open many files at once
```

`BETTERLETTER_HOME=<folder>` keeps the mail, the settings and the passwords of a run in a folder of its own.

## Installing on Linux

Every [release](https://github.com/rokartur/betterletter/releases) has a `.deb` and an `.rpm`, for x86_64 and for ARM
(aarch64). They need Debian 13, Ubuntu 24.04, Fedora 40 or anything newer, and a graphics driver with Vulkan. On
Debian 12 take `mesa-vulkan-drivers` from `bookworm-backports`: with the one of Debian 12 itself the window stayed black.

```sh
sudo apt install ./betterletter-*.deb       # Debian, Ubuntu
sudo dnf install ./betterletter-*.rpm       # Fedora
```

The app does not update itself on Linux: install the package of the next release over it. From the source:

```sh
scripts/install-linux.sh          # into ~/.local, or into the prefix you give it
```

This builds the app and installs it with its icon and its desktop entry, so that it can be chosen as the program for mail.
Wayland takes the icon of a window from that entry only: until the app is installed, one started with `cargo run` has the
plain icon of Wayland in the taskbar and in Alt+Tab.
What only macOS has is not shown on Linux: S/MIME, spell checking, sharing, Quick Look, the address book of the system. The whole list is in
[docs/linux.md](docs/linux.md).

## Making a release

```sh
BETTERLETTER_SIGN_IDENTITY="Developer ID Application: ..." \
BETTERLETTER_NOTARY_PROFILE=<profile> \
scripts/bundle.sh
```

This builds `dist/BetterLetter.app`, signs it, has Apple check it, and packs it as `dist/BetterLetter.zip`. Without the
variables the app is signed ad hoc, which is enough for your own computer. A bundle built on another computer is signed by
`scripts/sign.sh` alone. The build also reads:

| Variable | What for |
| --- | --- |
| `BETTERLETTER_GOOGLE_CLIENT_ID`, `BETTERLETTER_GOOGLE_CLIENT_SECRET` | Signing in with Google in the browser |
| `BETTERLETTER_MICROSOFT_CLIENT_ID` | Signing in with Microsoft |
| `BETTERLETTER_REPORTS` | The address error reports are written to |

The packages for Linux are made on GitHub, with the client IDs from the secrets of the repository. Put them into `dist`:

```sh
gh workflow run linux.yml --ref main
gh run download <run> --dir dist && mv dist/packages-*/* dist
```

Or in a container, once with `linux/amd64` and once with `linux/arm64`; the build reads the same variables, handed over
with `-e`:

```sh
docker build --platform linux/amd64 -t betterletter-linux linux
docker run --rm --platform linux/amd64 -v "$PWD:/src" -w /src betterletter-linux scripts/package-linux.sh
```

```sh
scripts/release.sh notes.md
```

This publishes the packed app and the packages as the GitHub release `v` and the version of `Cargo.toml`, after checking
that the app will take it. Raise the version first: `0.2.0`, or `0.2.0-beta.1` for a beta.

## How the app updates itself

On macOS, once a day and on Check for Updates in the menu, the app asks GitHub for the releases of this repository and
downloads the highest version above its own; betas only when the settings say so, which they do in a beta. It is put in place
on a restart the user asks for, or when the app is closed. The app takes a release only when it is newer, signed by the same team, and
runs on this macOS, so the team in `src/update.rs` has to match the certificate. Where the app cannot replace itself, as on
a disk image, it points to the page of the release.

## Where things are

- `core/`: the mail engine without any UI: IMAP, POP, SMTP, account discovery, OAuth, S/MIME, the local store.
- `src/`: the app; `src/ui/` holds what is on the screen, `src/trial.rs` tests it as a whole on the sample accounts.
- `locales/`: every text, in English and Polish.
- `macos/`, `linux/`, `scripts/`, `Icon/`: what makes an installed app out of the program.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). The fonts Geist, Inter and JetBrains Mono (SIL Open Font License) and the
icons of Lucide (ISC) keep their own licenses. `scripts/licenses.py` prints those of everything a build contains, and
`scripts/bundle.sh` puts them into the app as `Licenses.txt`.
