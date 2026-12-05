// The slicer the PC uses, in plain words (jobs-api.md, "Slicer";
// desktop-app.md, Settings › Slicer; app-ui.md, Settings; G-01): shared by
// the phone's read-only line and the Windows window's Settings › Slicer.
// Pure: it reads `GET /v1/slicer`'s answer and decides nothing.

import type { SlicerStatus } from '../api/types.ts';

/** `OrcaSlicer 2.1.1`, or the name alone when the version is not known. */
export function slicerName(found: NonNullable<SlicerStatus['found']>): string {
  return found.version && found.version !== 'unknown' ? `${found.name} ${found.version}` : found.name;
}

/** How it was found, in words. */
export const SLICER_HOW_WORDS: Readonly<Record<NonNullable<SlicerStatus['how']>, string>> = {
  chosen: 'You chose it',
  install_folder: 'Found where it is installed',
  path: 'Found on the PATH',
  override: 'Set for development (REFAB_SLICER_PATH)',
};

/** Nothing answers. */
// W-11 (ADR-0060 item 4): the slicer is found by itself at start and before each slice.
export const NO_SLICER = 'No slicer found. Install OrcaSlicer from orcaslicer.com, then Refab finds it by itself.';
/** The chosen program no longer answers. */
export const CHOSEN_SLICER_SILENT = 'The program you chose does not answer.';

/** The window's lines for Settings › Slicer: the slicer and how it was found, or why there is none. */
export function slicerLines(status: SlicerStatus): { title: string; detail?: string; path?: string } {
  if (status.found) {
    return { title: slicerName(status.found), detail: status.how ? SLICER_HOW_WORDS[status.how] : undefined, path: status.found.path };
  }
  if (status.chosen) return { title: CHOSEN_SLICER_SILENT, path: status.chosen };
  return { title: NO_SLICER };
}

/** The phone's one read-only line, and what to do when there is none. */
export function phoneSlicerLine(status: SlicerStatus): { line: string; hint?: string } {
  if (status.found) return { line: `${slicerName(status.found)} on the PC` };
  return { line: 'No slicer found on the PC', hint: 'Install OrcaSlicer on the PC; Refab finds it by itself.' };
}
