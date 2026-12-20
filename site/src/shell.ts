// What the landing page's shell works out without touching the page.

export type Theme = {
	id: string;
	label: string;
	family: string;
	tone: 'dark' | 'light';
	colours: Record<string, string>;
};

/** The theme a name picks, as `extends` does in theme.toml: a variant by its id, or a family,
 * which gives its light variant on a light screen when it has one. */
export function resolveTheme(name: string, themes: Theme[], light: boolean): Theme | undefined {
	const variant = themes.find((theme) => theme.id === name);
	if (variant) return variant;
	const family = themes.filter((theme) => theme.family === name);
	return (light && family.find((theme) => theme.tone === 'light')) || family[0];
}

/** What Tab makes of `line`: its last word grown as far as the names starting with it agree, and
 * closed with a space when only one is left. The first word is a command; the word after `theme`
 * is a theme. */
export function complete(line: string, commands: string[], themeNames: string[]): string {
	const words = line.split(' ');
	const word = words.pop() ?? '';
	const names = words.length === 0 ? commands : words[0] === 'theme' ? themeNames : [];
	const matches = names.filter((name) => name.startsWith(word));
	if (matches.length === 0) return line;
	let shared = matches[0];
	while (!matches.every((name) => name.startsWith(shared))) shared = shared.slice(0, -1);
	return [...words, shared].join(' ') + (matches.length === 1 ? ' ' : '');
}
