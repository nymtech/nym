import { readFileSync } from 'node:fs';
import { describe, it, expect } from 'vitest';
import { parseProbeFile } from '@nymproject/retrieval-indexer/checks';
// @ts-expect-error - plain ESM JS module, no type declarations
import { ROOTS } from '../../../indexed-sources.mjs';

// The coverage probes are the `path` probes in the retrieval probe file, which
// the mcp-checks workflow of nymtech/retrieval-indexer runs against nym.com. Its
// `store` block names the roots that the store checks count chunks under.
const PROBE_FILE = new URL('../../../mcp-probes/retrieval.json', import.meta.url);
const PROBE_TEXT = readFileSync(PROBE_FILE, 'utf-8');
const { probes, store } = JSON.parse(PROBE_TEXT) as {
  probes: { path?: { repo: string; path: string } }[];
  store?: { repo: string; github: string; tracks: unknown; roots: string[] };
};
const probePaths = probes.filter((p) => p.path?.repo === 'nymtech/nym').map((p) => p.path!.path);

const atOrUnder = (path: string, root: string) => path === root || path.startsWith(`${root}/`);

describe('code index coverage probes', () => {
  it('every root in ROOTS has a probe at or under it', () => {
    const unprobed = (ROOTS as string[]).filter((root) => !probePaths.some((p) => atOrUnder(p, root)));
    expect(unprobed, 'add a path probe to documentation/mcp-probes/retrieval.json for each of these roots').toEqual([]);
  });

  it('the probe file parses with the pinned runner, so mcp-checks can read it', () => {
    expect(() => parseProbeFile(PROBE_TEXT, 'retrieval.json')).not.toThrow();
  });

  it('the store block names the shards that cd-retrieval-store writes: docs from the develop head, code from the newest release', () => {
    expect(store).toMatchObject({ repo: 'nym', github: 'nymtech/nym', tracks: { docs: { branch: 'develop' }, code: { release: 'latest' } } });
  });

  it('the store block lists exactly the roots in ROOTS', () => {
    expect(store?.roots, 'set "store.roots" in documentation/mcp-probes/retrieval.json to ROOTS').toEqual(ROOTS);
  });

  it('every probe sits at or under a root in ROOTS', () => {
    const orphaned = probePaths.filter((p) => !(ROOTS as string[]).some((root) => atOrUnder(p, root)));
    expect(orphaned, 'these probes point outside ROOTS; remove them or add the root').toEqual([]);
  });
});
