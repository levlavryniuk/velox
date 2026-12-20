// Generates the docs pages from docs/user, the files `vx docs` embeds, so the site and the binary
// share one source. Run by `dev` and `build`; never edit what it writes.
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, extname, join, posix, relative } from 'node:path';

const source = join(import.meta.dirname, '../docs/user');
const pages = join(import.meta.dirname, 'src/content/docs/docs');
const languages = { '.toml': 'toml', '.rs': 'rust', '.py': 'python' };

const guides = readdirSync(source).filter((name) => name.endsWith('.md'));
const examples = readdirSync(join(source, 'examples'));

/** Where each file of docs/user is served, which is what a link to it has to become. */
const routes = new Map([
	['schema.json', '/docs/schema.json'],
	...guides.map((name) => [name, name === 'README.md' ? '/docs/' : `/docs/${name.slice(0, -3)}/`]),
	...examples.map((name) => [`examples/${name}/README.md`, `/docs/examples/${name}/`]),
]);

// shortcut: link-shaped text inside a code block is rewritten too, skip fences once a doc has one.
const relativeLink = /\]\((?![a-z]+:|#|\/)([^)#\s]+)(#[^)\s]*)?\)/g;

/** What a search result shows under a page's title: the first paragraph of `body` as plain text,
 * cut after the last sentence that ends within 160 characters, or at a word when none does. */
function description(body) {
	const plain = body
		.split('\n\n')[0]
		.replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
		.replace(/[`*]/g, '')
		.replace(/\s+/g, ' ')
		.trim();
	if (plain.length <= 160) return plain;
	const cut = plain.slice(0, 160);
	const sentence = cut.lastIndexOf('. ');
	return sentence > 60 ? cut.slice(0, sentence + 1) : `${cut.slice(0, cut.lastIndexOf(' '))}…`;
}

/** The page for the Markdown file at `from` (relative to docs/user): its title moves to the
 * frontmatter, where Starlight wants it, with a description, and its links point at the site's
 * routes. */
function page(from) {
	const text = readFileSync(join(source, from), 'utf8');
	const heading = /^# (.+)\n+/.exec(text);
	if (!heading) throw new Error(`${from} does not start with a "# Title" line`);
	const body = text.slice(heading[0].length).replace(relativeLink, (_, target, fragment = '') => {
		const path = posix.join(posix.dirname(from), target);
		const route = routes.get(path.endsWith('/') ? `${path}README.md` : path);
		if (!route) throw new Error(`${from} links to ${target}, which is not a page of the site`);
		return `](${route}${fragment})`;
	});
	const frontmatter = { title: heading[1], description: description(body) };
	if (!frontmatter.description) throw new Error(`${from} has no first paragraph to describe it by`);
	// The guide's heading is the product's name, which as a tab title would read "velox | velox":
	// there it has its name in the sidebar.
	if (from === 'README.md') frontmatter.head = [{ tag: 'title', content: 'User guide | velox' }];
	// A JSON object is a YAML one.
	return `---\n${JSON.stringify(frontmatter)}\n---\n\n${body}`;
}

/** A source file of an example as `vx docs examples/<name>` prints it: its path, then its text
 * in a fence longer than any run of backticks inside it. */
function listing(example, path) {
	const text = readFileSync(join(source, 'examples', example, path), 'utf8').trimEnd();
	const fence = '`'.repeat(Math.max(3, ...text.split(/[^`]/).map((run) => run.length + 1)));
	return `\n### ${path}\n\n${fence}${languages[extname(path)] ?? ''}\n${text}\n${fence}\n`;
}

/** Every file under `dir`, as a path relative to it. */
const filesIn = (dir) =>
	readdirSync(dir, { recursive: true, withFileTypes: true })
		.filter((entry) => entry.isFile())
		.map((entry) => relative(dir, join(entry.parentPath, entry.name)));

function writeIfChanged(path, text) {
	if (existsSync(path) && readFileSync(path, 'utf8') === text) return;
	mkdirSync(dirname(path), { recursive: true });
	writeFileSync(path, text);
}

/** The text of each page, by its path under `pages`. */
const generated = new Map(guides.map((name) => [name === 'README.md' ? 'index.md' : name, page(name)]));
for (const name of examples) {
	const sources = filesIn(join(source, 'examples', name)).filter((path) => path !== 'README.md');
	const listings = sources.sort().map((path) => listing(name, path));
	generated.set(`examples/${name}.md`, page(`examples/${name}/README.md`) + listings.join(''));
}

// Only what changed is written and only what lost its source is removed: a dev server watches
// these files, and one that sees them all vanish and come back loses its pages.
mkdirSync(pages, { recursive: true });
for (const path of filesIn(pages)) {
	if (!generated.has(path)) rmSync(join(pages, path));
}
for (const [path, text] of generated) {
	writeIfChanged(join(pages, path), text);
}
writeIfChanged(
	join(import.meta.dirname, 'public/docs/schema.json'),
	readFileSync(join(source, 'schema.json'), 'utf8'),
);
