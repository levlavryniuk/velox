import assert from 'node:assert/strict';
import { test } from 'node:test';
import { complete, resolveTheme, type Theme } from './shell.ts';

const theme = (id: string, family: string, tone: Theme['tone']): Theme => ({
	id,
	label: id,
	family,
	tone,
	colours: {},
});
const themes = [
	theme('gruvbox-dark', 'gruvbox', 'dark'),
	theme('gruvbox-light', 'gruvbox', 'light'),
	theme('nord', 'nord', 'dark'),
];

test('a family follows the screen and a variant is pinned', () => {
	assert.equal(resolveTheme('gruvbox', themes, false)?.id, 'gruvbox-dark');
	assert.equal(resolveTheme('gruvbox', themes, true)?.id, 'gruvbox-light');
	assert.equal(resolveTheme('gruvbox-dark', themes, true)?.id, 'gruvbox-dark');
});

test('a family with no light variant gives its dark one on a light screen', () => {
	assert.equal(resolveTheme('nord', themes, true)?.id, 'nord');
});

test('an unknown theme is none', () => {
	assert.equal(resolveTheme('solarised', themes, false), undefined);
});

test('Tab completes a command, then a theme after `theme`', () => {
	const commands = ['about', 'docs', 'help', 'theme'];
	const names = ['gruvbox', 'gruvbox-dark', 'gruvbox-light', 'nord'];
	assert.equal(complete('he', commands, names), 'help ');
	assert.equal(complete('theme n', commands, names), 'theme nord ');
	assert.equal(complete('theme gr', commands, names), 'theme gruvbox');
	assert.equal(complete('theme gruvbox-l', commands, names), 'theme gruvbox-light ');
});

test('Tab leaves alone what nothing starts with, and a second word of another command', () => {
	const commands = ['about', 'docs'];
	assert.equal(complete('x', commands, ['nord']), 'x');
	assert.equal(complete('docs n', commands, ['nord']), 'docs n');
	assert.equal(complete('', commands, ['nord']), '');
});
