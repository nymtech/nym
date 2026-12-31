import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { anchorsOf, pagesByRoute } from './anchors.mts';
import { inlinePage } from './inline.mts';
import { explicitAnchor, walk } from './rules/util.mts';
import { openRepo } from '../snippets/repo.mts';
import { must } from '../snippets/testing.mts';

const DOCS_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const NOTES = path.join(DOCS_ROOT, 'components/operators/snippets/changelog');
const forwarded: Record<string, string[]> = JSON.parse(fs.readFileSync(path.join(DOCS_ROOT, 'components/operators/changelog-anchors.json'), 'utf-8'));

describe('changelog', () => {
  it('forwards each old anchor to a page that has it', () => {
    const pages = pagesByRoute();
    const { aliases } = openRepo();
    for (const [route, anchors] of Object.entries(forwarded)) {
      const file = must(pages.get(route.slice(1)), `the page of ${route}`);
      const ids = anchorsOf(inlinePage(path.join(DOCS_ROOT, 'content', file), { root: DOCS_ROOT, aliases }).tree);
      expect(anchors.filter((a) => !ids.has(a)), route).toEqual([]);
    }
  });

  // Each file counts its headings alone, so two plain "### Features" get one id on the page
  it('gives each heading below the title of an entry its own anchor', () => {
    const seen: string[] = [];
    for (const year of fs.readdirSync(NOTES).filter((d) => /^\d{4}$/.test(d))) {
      for (const name of fs.readdirSync(path.join(NOTES, year))) {
        const { tree } = inlinePage(path.join(NOTES, year, name), { root: DOCS_ROOT });
        walk(tree, (node) => {
          if (node.type !== 'heading' || node.depth < 3) return;
          seen.push(must(explicitAnchor(node), `the anchor of a heading in ${year}/${name}, line ${node.position?.start.line}`));
        });
      }
    }
    expect(seen.filter((a, i) => seen.indexOf(a) !== i)).toEqual([]);
  });
});
