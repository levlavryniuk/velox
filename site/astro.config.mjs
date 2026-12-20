// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { codeThemes, docsPaletteCss } from './theme.mjs';

const site = 'https://velox.lavryniuk.com';

export default defineConfig({
	site,
	// Compressing drops the space between a word and a link on the next line of the source.
	compressHTML: false,
	// The landing page shows docs/screenshot.png, which is outside this directory.
	vite: { server: { fs: { allow: ['..'] } } },
	integrations: [
		starlight({
			title: 'velox',
			description:
				'A terminal coding agent in Rust: a small headless Core, everything else is a plugin.',
			social: [
				{ icon: 'github', label: 'GitHub', href: 'https://github.com/levlavryniuk/velox' },
			],
			head: [
				{ tag: 'style', content: docsPaletteCss },
				// The card a shared link shows; Starlight writes the rest of the Open Graph tags.
				{ tag: 'meta', attrs: { property: 'og:image', content: `${site}/og.png` } },
			],
			customCss: ['./src/styles/base.css', './src/styles/terminal.css'],
			expressiveCode: {
				themes: codeThemes,
				// The code styles ride in the page: as a stylesheet of their own they arrive after the
				// first paint, and everything from the first code block down appears late.
				emitExternalStylesheet: false,
				// A code block is a bordered stretch of the same ground, with no window drawn around it,
				// and a shell command wraps, so the copy button never covers its end.
				defaultProps: { frame: 'none', overridesByLang: { sh: { wrap: true } } },
				styleOverrides: {
					borderRadius: '6px',
					borderColor: 'var(--vx-surface)',
					codeBackground: 'var(--vx-background)',
					codeFontFamily: 'var(--vx-mono)',
					codeFontSize: 'var(--sl-text-code)',
					uiFontFamily: 'var(--vx-mono)',
					frames: { frameBoxShadowCssValue: 'none' },
				},
			},
			// The pages are generated from docs/user by sync.mjs.
			sidebar: [
				{ label: 'User guide', slug: 'docs' },
				'docs/config',
				'docs/keybinds',
				'docs/theme',
				'docs/providers',
				'docs/skills',
				'docs/stats',
				{ label: 'Plugins', items: ['docs/sdk', 'docs/protocol'] },
				{ label: 'Plugin examples', items: [{ autogenerate: { directory: 'docs/examples' } }] },
			],
		}),
	],
});
