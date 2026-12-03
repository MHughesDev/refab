// The projects reader's types live in @refab/client, shared with the
// Windows app (ADR-0035); this module keeps the app's import path. The
// requests are RefabApi's (`listProjects`, `getProject`, `listProjectFiles`,
// `addProjectNote`), which RefabClient inherits.

export * from '@refab/client/api/projects';
