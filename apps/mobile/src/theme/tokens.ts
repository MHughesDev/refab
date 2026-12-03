// The design tokens (docs/specs/app-ui.md, "Design" → "Look") now live in
// @refab/client, shared with the Windows window (ADR-0035). Every screen and
// every Refab card still takes its colours from the app's one theme module
// (./index.ts), which reads them from here (the test
// `theme_is_the_only_source_of_colours` scans src for others).

export * from '@refab/client/theme/tokens';
