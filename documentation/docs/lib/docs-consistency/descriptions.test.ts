import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';
import matter from 'gray-matter';
import { buildDocsMetadata } from '../../app/(docs)/seo';

// A page without a description falls back to one shared sentence, so search engines see
// the same text on every such page. This keeps each page's description its own.

const DOCS = path.resolve(__dirname, '../..');
const PAGES = path.join(DOCS, 'content');

function walk(dir: string, match: RegExp): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk(p, match) : match.test(e.name) ? [p] : [];
  });
}

function routeOf(file: string) {
  const parts = path
    .relative(PAGES, file)
    .replace(/\.mdx?$/, '')
    .split(path.sep);
  return parts[parts.length - 1] === 'index' ? parts.slice(0, -1) : parts;
}

describe('page descriptions', () => {
  it('are different on every page', () => {
    const pages = new Map<string, string[]>();
    for (const file of walk(PAGES, /\.mdx?$/)) {
      const route = routeOf(file);
      const { data } = matter(fs.readFileSync(file, 'utf8'));
      const description = String(buildDocsMetadata(data, route).description);
      pages.set(description, [
        ...(pages.get(description) ?? []),
        `/${route.join('/')}`,
      ]);
    }
    expect(pages.size).toBeGreaterThan(200);
    expect([...pages.values()].filter((routes) => routes.length > 1)).toEqual([]);
  });
});

describe('links in components', () => {
  // A raw <a> leaves out the /docs base path, so the link returns 404 on nym.com.
  it('do not use a raw <a> for a docs page', () => {
    const raw = /<a\s[^>]*href=(?:\{[a-z]+\}|["']\/)/;
    const files = walk(path.join(DOCS, 'components/demos'), /\.[jt]sx$/);
    expect(files.length).toBeGreaterThan(0);
    expect(
      files
        .filter((f) => raw.test(fs.readFileSync(f, 'utf8')))
        .map((f) => path.relative(DOCS, f)),
    ).toEqual([]);
  });
});
