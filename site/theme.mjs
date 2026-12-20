// The colours of the site are velox's own: every bundled theme, read from the TUI's source so the
// site cannot drift from it. The keys are the theme keys of docs/user/theme.md.
import { readFileSync } from 'node:fs';

// Relative to site/, where the package scripts run: a page that imports this module is bundled,
// and its own location is no longer this file's.
const source = readFileSync('../crates/velox-terminal-ui/src/theme/bundled.rs', 'utf8');
const families = source.slice(source.indexOf('static FAMILIES'));
const entry =
	/name: "([^"]+)"|id: "([^"]+)",\s+label: "([^"]+)"|(\w+): Colour::Rgb\(0x(\w\w), 0x(\w\w), 0x(\w\w)\)/g;

/** Every bundled theme in the order of bundled.rs: a family's dark variant, then its light one. */
export const themes = [];
let family;
for (const [, name, id, label, key, red, green, blue] of families.matchAll(entry)) {
	if (name) family = name;
	else if (id) {
		const tone = themes.at(-1)?.family === family ? 'light' : 'dark';
		themes.push({ id, label, family, tone, colours: {} });
	} else themes.at(-1).colours[key] = `#${red}${green}${blue}`;
}
if (themes.length === 0 || themes.some((theme) => Object.keys(theme.colours).length !== 9)) {
	throw new Error('theme.mjs no longer understands bundled.rs: a theme has to give nine colours');
}

// The site itself is drawn in velox's default, Catppuccin: Mocha on a dark screen and Latte on a
// light one, as the TUI picks by the terminal's background.
const palette = (id) => themes.find((theme) => theme.id === id).colours;
const mocha = palette('catppuccin-mocha');
// `muted` is Subtext 1 where the theme has Subtext 0: that one is under 4.5:1 on a page.
const latte = { ...palette('catppuccin-latte'), muted: '#5c5f77' };

const properties = (palette) =>
	Object.entries(palette)
		.map(([key, colour]) => `--vx-${key}:${colour}`)
		.join(';');

/** The palettes as the `--vx-*` custom properties the stylesheets are written in, for the docs:
 * Starlight says which theme is on with `data-theme`. */
export const docsPaletteCss = `:root{${properties(mocha)}}:root[data-theme='light']{${properties(latte)}}`;

/** The same for the landing page, which has no theme switch and follows the system. */
export const shellPaletteCss = `:root{${properties(mocha)}}@media (prefers-color-scheme:light){:root{${properties(latte)}}}`;

/** A code theme that colours what the TUI colours, and nothing else: comments, strings, constants
 * and keywords, by the scopes of crates/velox-terminal-ui/src/highlight.rs and in the colours the
 * `code_*` theme keys default to. An operator stays text, as it does there. */
const codeTheme = (name, type, { text, accent, dim, success, warning, background, surface }) => ({
	name,
	type,
	colors: {
		'editor.foreground': text,
		'editor.background': background,
		'editor.selectionBackground': surface,
	},
	tokenColors: [
		{ scope: 'comment', settings: { foreground: dim } },
		{ scope: 'string', settings: { foreground: success } },
		{ scope: 'constant', settings: { foreground: warning } },
		{ scope: ['keyword', 'storage'], settings: { foreground: accent } },
		// The last two are what this highlighter's shell grammar calls a command's bare words and
		// flags, which the TUI's leaves plain.
		{
			scope: ['keyword.operator', 'string.unquoted.argument', 'constant.other.option'],
			settings: { foreground: text },
		},
	],
});

export const codeThemes = [codeTheme('velox-dark', 'dark', mocha), codeTheme('velox-light', 'light', latte)];
