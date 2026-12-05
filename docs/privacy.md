# Refab privacy policy

Refab is open-source software you install on your own Windows PC and Android phone. There is no Refab account and no Refab server. The developer receives nothing from your copy of Refab.

- **Your data stays on your PC.** Printers, jobs, files, photos, projects and settings are stored on the PC where Refab is installed, in `%LOCALAPPDATA%\Refab Data`. The phone app shows them by talking to that PC over your local network, after you pair it with the QR code on the PC. If you turn on **Reach from anywhere** on the PC, a paired phone can also reach it from other networks, directly and encrypted end to end, with no relay. To find each other, the PC and phone ask public STUN servers for their own public address and leave encrypted address notes in the BitTorrent DHT, a public network of computers; these see your public IP addresses, but nothing you send and not who you are.
- **Printers on your network.** The PC talks to your printers directly: over USB, or on your local network for network printers. When you choose to look for printers, the PC sends one local network lookup (mDNS) that only devices on your network can answer. A printer's access code or API key is stored encrypted on the PC (Windows DPAPI) and sent only to that printer.
- **Photos → CAD.** Photos you take of a part for Photos → CAD go from your phone to your PC and are processed there. They never leave your PC.
- **The Refab Assistant** sends your conversation, and what Refab's tools return to answer it (for example a printer's status, file names or a part's measurements), to the AI model you chose in Settings → Assistant, and nowhere else:
  - **Anthropic** (the default): to Anthropic's API, with the API key you entered. Anthropic's privacy terms apply.
  - **An OpenAI-compatible address**: to the address you entered, such as a cloud provider (that provider's privacy terms apply) or a model server on this PC or another computer on your local network. With a model on your own PC or network, nothing leaves your network. A key you enter for an address is only ever sent to that address.
  - **Off**: nothing is sent. Agents you connect on your PC (Claude Code, Claude Desktop, others) send what you ask them to their own services, under their own terms; Refab gives them only what their grant allows.

  Without a key where one is needed, nothing is sent. Your keys are stored encrypted on your PC and never sent anywhere but their own provider.
- **Updates.** The Windows app checks GitHub for a newer version once a day and installs it by itself when no printer is busy (`bridge.auto_update`, on by default; ADR-0060). That request carries nothing about you beyond what any web request does.
- **The scan engine.** The first time you scan or design from photos, the PC downloads the scan engine from Refab's release on GitHub by itself (ADR-0060); `Update the scan engine` downloads a newer one when you click it. Only a scan you asked for, or your click, starts it, and the request carries nothing about you beyond what any web request does.
- **Diagnostics.** `Save diagnostics…` in the Windows app's Settings › About writes one file for a bug report, only when you click it, to the place you choose. Keys, tokens, names, file names, addresses and your Windows user name are taken out first. Refab sends it nowhere; you decide whether to attach it to a report. What it holds: [support.md](support.md).
- **Nothing else** is collected, sent or sold. No analytics, no advertising, no tracking, no crash reports.
- The phone uses the camera only to scan the pairing code and, when you choose, to photograph a part for Photos → CAD; those photos go to your PC. The pairing code is read on the phone itself: each camera picture is read and deleted at once, and none is kept or sent.
- **No Google services in the phone app.** The app contains no Google Play services, no ML Kit and no other SDK that reports to Google or anyone else, so the app sends nothing to Google. (Google Play itself, if you installed Refab from it, works under Google's own terms, as for any app.)

Questions: open an issue on the project's GitHub repository (github.com/MHughesDev/refab).

This policy is the file `docs/privacy.md` in Refab's GitHub repository: https://github.com/MHughesDev/refab/blob/main/docs/privacy.md. The Windows app's Settings › About and the phone's Settings link to it, and so does the Google Play listing. A change to what Refab sends changes this file in the same release.
