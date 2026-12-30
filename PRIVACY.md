# Privacy

BetterLetter has no server of its own, no analytics and no advertising. Nobody but you and your mail provider sees your mail.
Its makers get nothing, unless you send them a message.

## What stays on your computer

- Your mail, its attachments, drafts, rules and settings, in `~/Library/Application Support/BetterLetter`, on Linux in
  `~/.local/share/betterletter`. They are not encrypted there; FileVault or LUKS encrypts them together with the rest of the disk.
- Passwords and sign-in tokens, in your login keychain, on Linux in KWallet or GNOME Keyring.
- A few details of the last error, in `crash.txt` in the same folder, until the next start.

Removing an account removes its mail and its password from the computer. The mail on the server stays.

## Whom the app talks to

| Who | When | What they learn |
| --- | --- | --- |
| Your mail servers | While the app runs | What any mail program tells them: your address, your password or token, and what you do with your mail |
| Google or Microsoft | When you sign in there through the browser, and later to renew the access | That BetterLetter was allowed to read and send your mail |
| The domain of a new address, Thunderbird's database of mail servers (`autoconfig.thunderbird.net`) and DNS | When you add an account of a provider the app does not know | The domain. The addresses of well-known providers are looked up nowhere |
| Whoever hosts a picture in a message | When the picture loads. By itself that happens only for people you know; you can have it always, or only when you ask | Your network address and the time |
| A page you link to | When you ask for a preview of the link while writing | Your network address and the time |
| A mailing list | When you click Unsubscribe | What its link contains |
| GitHub | On macOS, once a day, to look for a new version, and when there is one, to download it; it can be turned off in the settings | Your network address and the time |

## Your contacts

On macOS, if you allow it, the app reads the names, addresses and pictures in your address book to complete addresses and to show who
writes. They are not copied anywhere.

## Error reports

After an error the app offers to write a report. It opens as an ordinary message: the version, the kind of computer and the
place in the program where the error happened. You can read and change it, and it goes nowhere until you send it.

## Google user data

The use of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited
Use requirements. The app asks for `https://mail.google.com/` because IMAP and SMTP accept no narrower permission, uses it only
to show, sort and send your mail on your computer, and passes nothing on to anyone.
