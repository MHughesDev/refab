# Refab privacy policy

Refab is open-source software you install on your own Windows PC and Android phone. There is no Refab account and no Refab server.

- **Your data stays on your PC.** Printers, jobs, files, photos, projects and settings are stored on the PC where Refab is installed, in `%LOCALAPPDATA%\Refab Data`. The phone app shows them by talking to that PC over your local network, after you pair it with the QR code on the PC.
- **The Refab Assistant** sends your conversation, and what Refab's tools return to answer it (for example a printer's status, file names or a part's measurements), to the AI model you chose in Settings → Assistant, and nowhere else:
  - **Anthropic** (the default): to Anthropic's API, with the API key you entered. Anthropic's privacy terms apply.
  - **An OpenAI-compatible address**: to the address you entered, such as a cloud provider (that provider's privacy terms apply) or a model server on this PC or another computer on your local network. With a model on your own PC or network, nothing leaves your network. A key you enter for an address is only ever sent to that address.
  - **Off**: nothing is sent. Agents you connect on your PC (Claude Code, Claude Desktop, others) send what you ask them to their own services, under their own terms; Refab gives them only what their grant allows.

  Without a key where one is needed, nothing is sent. Your keys are stored encrypted on your PC and never sent anywhere but their own provider.
- **Updates.** The Windows app checks GitHub for a newer version once a day (you can turn this off). That request carries nothing about you beyond what any web request does.
- **Nothing else** is collected, sent or sold. No analytics, no advertising, no tracking.
- The phone uses the camera only to scan the pairing code and, when you choose, to photograph a part for Photos → CAD; those photos go to your PC.

Questions: open an issue on the project's GitHub repository.
