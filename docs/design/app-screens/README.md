# App screens (reference design)

The reference screens for the Android app (`docs/specs/app-ui.md`, "Design") and the Windows app (`docs/specs/desktop-app.md`, "Design"). Each `.dc.html` file is one screen (phone 390 × 844, the printer page 390 × 1500 to show the whole scroll; Windows 1280 × 800), plain HTML with inline styles, readable as text: the layout, words, sizes and colours to build from. The same screens are on the owner's design canvas.

| File | Screen |
|---|---|
| `Main.dc.html` | Home, first open: empty chat with suggestions |
| `Printing.dc.html` | Home while printing, with an approval waiting |
| `Printers.dc.html` | Printers: every printer with its status |
| `PrinterPage.dc.html` | A printer's full page (replaces the sheet) |
| `Menu.dc.html` | The menu |
| `AddFind.dc.html` | Add printer: find your printer |
| `AddPrinter.dc.html` | Add printer: confirm what was read from the printer |
| `Projects.dc.html` | Saved projects |
| `Project.dc.html` | One project |
| `DesktopHome.dc.html` | Windows: Home |
| `DesktopPrinter.dc.html` | Windows: a printer's page |
| `DesktopJobs.dc.html` | Windows: Jobs with the detail panel |
| `DesktopSettings.dc.html` | Windows: Settings (Updates) |

The spec wins where they differ. The fonts in the files (Inter) stand in for the system font (the phone's, and Segoe UI Variable on Windows).
