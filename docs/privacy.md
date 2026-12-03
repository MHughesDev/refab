# Refab privacy policy

Refab is open-source software you install on your own Windows PC and Android phone. There is no Refab account and no Refab server.

- **Your data stays on your PC.** Printers, jobs, files, photos, projects and settings are stored on the PC where Refab is installed, in `%LOCALAPPDATA%\Refab`. The phone app shows them by talking to that PC over your local network, after you pair it with the QR code on the PC.
- **The Refab Assistant** sends your conversation, and what the Assistant needs to answer (for example a printer's status or a part's measurements), to the AI model provider whose API key you entered (Anthropic). Their privacy terms apply to that. Without a key, nothing is sent.
- **Updates.** The Windows app checks GitHub for a newer version once a day (you can turn this off). That request carries nothing about you beyond what any web request does.
- **Nothing else** is collected, sent or sold. No analytics, no advertising, no tracking.
- The phone uses the camera only to scan the pairing code and, when you choose, to photograph a part for Photos → CAD; those photos go to your PC.

Questions: open an issue on the project's GitHub repository.
