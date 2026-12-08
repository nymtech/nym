import { readFileSync } from 'node:fs';
import { describe, it, expect } from 'vitest';
import { parseProbeFile } from '@nymproject/retrieval-indexer/checks';
// @ts-expect-error - plain ESM JS module, no type declarations
import { ROOTS, TS_ROOTS, CODE_SHARDS } from '../../../indexed-sources.mjs';

// The coverage probes are the `path` probes in each producer's probe file, which
// the mcp-checks workflow of nymtech/retrieval-indexer runs against nym.com. Its
// `store` block names the roots that the store checks count chunks under.
interface ProbeFile {
  probes: { path?: { repo: string; path: string } }[];
  store?: { repo: string; github: string; tracks: unknown; roots: string[] };
}

const atOrUnder = (path: string, root: string) => path === root || path.startsWith(`${root}/`);

type CodeShard = { repo: string; roots: string[]; probeFile: string };
const { code, 'code-ts': codeTs } = CODE_SHARDS as Record<'code' | 'code-ts', CodeShard>;

// What cd-retrieval-store writes for each code shard's repo: nym writes docs from
// the develop head and code from the newest release; nym-ts writes code from the
// develop head.
const SHARDS = [
  { ...code, tracks: { docs: { branch: 'develop' }, code: { release: 'latest' } } },
  { ...codeTs, tracks: { branch: 'develop' } },
];

describe.each(SHARDS)('code index coverage probes in $probeFile', ({ repo, roots, probeFile: file, tracks }) => {
  const text = readFileSync(new URL(`../../../mcp-probes/${file}`, import.meta.url), 'utf-8');
  const { probes, store } = JSON.parse(text) as ProbeFile;
  const probePaths = probes.filter((p) => p.path?.repo === 'nymtech/nym').map((p) => p.path!.path);

  it('every root has a probe at or under it', () => {
    const unprobed = roots.filter((root) => !probePaths.some((p) => atOrUnder(p, root)));
    expect(unprobed, `add a path probe to documentation/mcp-probes/${file} for each of these roots`).toEqual([]);
  });

  it('the probe file parses with the pinned runner, so mcp-checks can read it', () => {
    expect(() => parseProbeFile(text, file)).not.toThrow();
  });

  it('the store block names the shards that cd-retrieval-store writes', () => {
    expect(store).toMatchObject({ repo, github: 'nymtech/nym', tracks });
  });

  it('the store block lists exactly the roots of its shard', () => {
    expect(store?.roots, `set "store.roots" in documentation/mcp-probes/${file} to the roots in indexed-sources.mjs`).toEqual(roots);
  });

  it('every probe sits at or under a root of its shard', () => {
    const orphaned = probePaths.filter((p) => !roots.some((root) => atOrUnder(p, root)));
    expect(orphaned, 'these probes point outside the roots of this shard; move them, remove them or add the root').toEqual([]);
  });
});

describe('code index root lists', () => {
  it('CODE_SHARDS holds ROOTS and TS_ROOTS', () => {
    expect([code.roots, codeTs.roots]).toEqual([ROOTS, TS_ROOTS]);
  });

  it('no path is in both ROOTS and TS_ROOTS, so no file is indexed into two shards', () => {
    const overlap = (ROOTS as string[]).filter((a) => (TS_ROOTS as string[]).some((b) => atOrUnder(a, b) || atOrUnder(b, a)));
    expect(overlap).toEqual([]);
  });
});
