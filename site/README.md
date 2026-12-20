# The velox website

An [Astro Starlight](https://starlight.astro.build) site: a landing page that is a shell, and the
docs.

```sh
bun install
bun run dev      # http://localhost:4321
bun run build    # static files in dist/
bun run test     # the shell's completion and theme names
```

Run the scripts from this directory: the build reads the repository around it by relative path.

It is served at <https://velox.lavryniuk.com> by a Vercel project whose Root Directory is `site`.
`vercel.json` names the build command, since the framework's own would skip `sync.mjs`, and
redirects `/docs` to `/docs/`, so that a search engine sees each page at one address. The
project has to keep "Include files outside the root directory in the Build Step" on, which is
Vercel's default.

- **Docs** are generated, not written here: `sync.mjs` builds them from
  [`docs/user/`](../docs/user/), the same files `vx docs` embeds in the binary. To change a page,
  edit its file there. To add one, add the file there and its entry to the sidebar in
  `astro.config.mjs`. A link in those files to something that is not a page of the site fails
  the build.
- **Colours** are velox's bundled themes, which `theme.mjs` reads from
  `crates/velox-terminal-ui/src/theme/bundled.rs`.
- **The landing page** is `src/pages/index.astro`. What a command prints is a `<template>` in
  that file; a new command is a new template and a line in its `commands` list.
- **The card a shared link shows** is `public/og.png`: a 1200×630 screenshot of the built
  landing page in headless Chromium, with the version taken out of its footer so that a release
  does not date it. Take it again when the first screen changes.
