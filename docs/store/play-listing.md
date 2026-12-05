# Google Play listing

The text and assets for Refab's store listing in the Play Console (**Grow › Store presence › Main store listing**). The owner pastes the blocks below as they are. `docs/store/check_listing.py` (run by `just store-check`, part of `just check`) fails when a block is over Play's limit or a promise this page makes is missing from it.

Package name: `app.refab.mobile` (`apps/mobile/app.json`).

## App name
Play's limit: 30 characters.

```text
Refab
```

## Short description
Play's limit: 80 characters.

```text
Run your 3D printers from your phone, safely, through Refab on your Windows PC.
```

## Full description
Play's limit: 4,000 characters. Plain text: Play shows no Markdown.

```text
Refab lets you and an AI assistant run your 3D printers from your phone, with you approving every print.

Refab is not a cloud service. It runs on your own Windows PC, which talks to your printers over USB or your local network. This phone app is a remote for that PC: it works on the same local network, after you pair it by scanning a QR code shown in the Refab app on the PC. If you turn on Reach from anywhere on the PC, it also works from other networks, directly and encrypted, with no relay. There is no account to create and no Refab server.

You need the Refab app for Windows, installed on the PC your printers are connected to. It is free and open source: download it from Refab's GitHub releases. Without it, this phone app can do nothing.

What you can do from your phone
- Chat with the Refab Assistant: "print this bracket", "how is my print going?", "make a knob like this one from photos".
- Approve or turn down every print before it starts, with a check that the bed is clear.
- See each printer's progress, temperatures and time left, and Stop a printer or every printer at once.
- Add printers: USB printers running Marlin, and network printers running Klipper (Moonraker) or OctoPrint.
- Photograph a broken or missing part and let your PC turn the photos into a model you can print (Photos to CAD).
- Keep your projects, files, designs and notes together, and see every print you made.

Safety comes first
- A print, heating, moving or any G-code needs your approval in the app, or limits you set yourself on the PC.
- Your PC enforces temperature limits and checks every file before it reaches a printer, even if something else goes wrong.
- Approve, Stop and the kill switch are buttons for you only. No AI agent can press them, change a safety setting or see a key.

Your data stays yours
- Printers, jobs, photos, projects and settings stay on your PC.
- The phone talks only to your PC, over an encrypted connection.
- The Assistant uses the AI model you choose: Anthropic with your own API key, an OpenAI-compatible service, a model running on your own PC or network, or none at all. Only your conversation goes to the model you chose.
- No analytics, no advertising, no tracking.

Requirements
- A Windows PC with the Refab app, on the same local network as this phone.
- A supported printer: Marlin over USB (such as a Creality Ender 3), Klipper with Moonraker, or OctoPrint.
- For the Assistant: an API key from Anthropic or another provider, or a model you run yourself. Everything else works without one.

Refab is open source under the MIT licence. Source code, the Windows app, help and bug reports: github.com/MHughesDev/refab
```

## Category and tags
- **App category:** Tools. (Productivity is the other fit; Tools is where printer-control apps sit.)
- **Tags:** pick the closest the Console offers to 3D printing, smart home and remote control.
- **Contains ads:** No. **In-app purchases:** No. **Price:** Free.

## Contact details
- **Website:** https://github.com/MHughesDev/refab
- **Email:** required by Play and shown publicly. The owner chooses an address for Refab (owner-setup item 3); it is not in this repository on purpose.
- **Privacy policy:** https://github.com/MHughesDev/refab/blob/main/docs/privacy.md (the same file the apps link to).

## Graphics
- **App icon:** 512 × 512 PNG, the app's launcher icon.
- **Feature graphic:** 1024 × 500, the wordmark on the app's background colour, with a phone showing the chat and an approval. No text other than the name.
- **Phone screenshots:** 4 to 8, portrait, 1080 × 2400 (9:20), from a real phone paired with a real PC, in light theme, with English text. One dark-theme shot at most. No ID, IP address, real person's name or key may be on screen: name the printers `Ender 3` and `Voron`, the phone `Pixel`, and the project `Drawer knob`.

## Screenshots to take
In this order (the first three are the ones Play shows most):
1. **The chat with a print waiting for approval:** the Assistant has prepared `Benchy` for `Ender 3`, and the approval card shows the material, temperatures, `The bed is clear` and `Approve`.
2. **A printer printing:** the printer page with progress, layer, time left, nozzle and bed temperatures, and the red `Stop`.
3. **Photos to CAD:** the capture card guiding the photos of a part, then the design preview with its sizes.
4. **The empty chat:** `What shall we make?` with its three suggestions, and the status strip with two printers.
5. **Pairing:** the pairing screen with the camera on the QR code (shoot the PC screen's code; crop out anything personal).
6. **Jobs:** `Needs your OK`, `Printing` and `Up next`.
7. **A project:** its designs, files grouped by kind and its notes.
8. **Settings → Assistant:** the model provider choice (`Anthropic`, `OpenAI-compatible`, `Off`).

## Other Console answers
- **Content rating** (IARC questionnaire): a utility; no violence, sexual content, gambling or user-to-user communication with strangers. The Assistant is a chat with an AI model the user configures; answer the AI-generated content question "yes" where asked, and say the user chooses the model.
- **Target audience:** 18 and over (it runs machines that heat to 250 °C).
- **Data safety:** see `data-safety.md`.
- **App access:** the app does nothing without a paired PC. Give Play's reviewers instructions: "Refab needs the Refab Windows app on a PC on the same network; without it the app shows the pairing screen only. Install the Windows app from the GitHub releases, open Phones & agents › Turn on phone access, and scan the QR code." Add a short screen recording of pairing if the Console asks.
