// Writes one nym shard to the public retrieval store
// (documentation/MCP-SERVER.md, "The nym write"): `docs` (nym/docs) from
// develop, `code` (nym/code) from the newest release, or `code-ts` (nym-ts/code)
// from develop.
//
// It reads the index file that generate-index.mjs or generate-code-index.mjs
// wrote in this run, and writes its vectors: it embeds nothing itself, so the
// store holds the vectors the generator made. The store skips a chunk whose id
// and content hash it already has. The shard's source revision is
// RETRIEVAL_SOURCE_REV (the release commit for `code`), or else GITHUB_SHA.
//
// Run from documentation/docs after the generator, with REQUIRE_EMBEDDINGS set
// so that it fails rather than write a file without vectors:
//   RETRIEVAL_STORE_WRITE_URL=... RETRIEVAL_STORE_CA_CERT="$(cat ca.pem)" node lib/retrieval/write-store.mts docs|code|code-ts

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import pg from 'pg';
import { embedText, type EmbedProvider } from '@nymproject/retrieval-indexer/embed';
import { indexShard, storeConnection, type Modality } from '@nymproject/retrieval-indexer/store';
import type { DocIndex } from '@nymproject/retrieval-indexer/types';
import { PUBLIC_DIR } from './pages-source.mjs';
import { CODE_SHARDS } from '../../../indexed-sources.mjs';

const DIM = 1024;
// The models are the ones the MCP route embeds queries with (pages/api/mcp.ts).
// The code targets take their repo and file from CODE_SHARDS, as the generator does.
const CODE_MODEL = 'voyage-code-3';
const TARGETS = {
  docs: { repo: 'nym', modality: 'docs', file: 'docs-index.json', model: 'voyage-3-large' },
  code: { repo: CODE_SHARDS.code.repo, modality: 'code', file: CODE_SHARDS.code.indexFile, model: CODE_MODEL },
  'code-ts': { repo: CODE_SHARDS['code-ts'].repo, modality: 'code', file: CODE_SHARDS['code-ts'].indexFile, model: CODE_MODEL },
} satisfies Record<string, { repo: string; modality: Modality; file: string; model: string }>;
type Target = keyof typeof TARGETS;
const isTarget = (name: string | undefined): name is Target => name !== undefined && Object.hasOwn(TARGETS, name);
// A shard that loses more than this share of its rows in one run is refused: a
// lost content directory or a broken walk would otherwise delete that part of
// the public index. ALLOW_SHRINK=1 lets an intended large removal through. The
// package checks it against the rows it holds under the store lock.
const MAX_SHRINK = 0.2;

/** A provider that answers only from the index file's vectors, and refuses a file of another model. */
export function fileProvider(index: DocIndex, model: string, dim = DIM): EmbedProvider {
  if (!index.embedding?.dim) {
    throw new Error('the index file has no vectors: run the generator with VOYAGE_API_KEY and REQUIRE_EMBEDDINGS set');
  }
  if (index.embedding.model !== model || index.embedding.dim !== dim) {
    throw new Error(`the index file is embedded with ${index.embedding.model} (${index.embedding.dim}), but the store is written with ${model} (${dim})`);
  }
  const known = new Map(index.chunks.filter((c) => c.vector?.length).map((c) => [embedText(c), c.vector]));
  return {
    name: 'voyage',
    model,
    dim,
    async embed(texts) {
      return texts.map((t) => {
        const vector = known.get(t);
        if (!vector) throw new Error(`the index file has no vector for a chunk that starts "${t.slice(0, 80)}"`);
        return vector;
      });
    },
  };
}

async function main(target: string | undefined): Promise<void> {
  if (!isTarget(target)) throw new Error(`usage: write-store.mts ${Object.keys(TARGETS).join('|')}`);
  const url = process.env.RETRIEVAL_STORE_WRITE_URL;
  if (!url) throw new Error('write-store: RETRIEVAL_STORE_WRITE_URL is not set');
  const sourceRev = process.env.RETRIEVAL_SOURCE_REV || process.env.GITHUB_SHA || null;
  const maxShrink = process.env.ALLOW_SHRINK === '1' ? undefined : MAX_SHRINK;

  // One client, not a pool: a write run is one transaction on one connection.
  const db = new pg.Client(storeConnection(url, process.env.RETRIEVAL_STORE_CA_CERT));
  await db.connect();
  try {
    // A run waits for the store-wide lock while another producer writes, which
    // is correct. A transaction left open elsewhere would hold it indefinitely;
    // this turns that into a failed run instead of a job that never ends.
    await db.query("set lock_timeout = '5min'");
    const { repo, modality, file, model } = TARGETS[target];
    const index: DocIndex = JSON.parse(readFileSync(path.join(PUBLIC_DIR, file), 'utf-8'));
    const provider = fileProvider(index, model);
    const chunks = index.chunks.map(({ vector: _vector, ...chunk }) => chunk);
    const stats = await indexShard(db, { repo, modality, chunks, provider, maxShrink, sourceRev });
    console.log(`${repo}/${modality} (${model}) at ${sourceRev ?? 'no revision'}: ${stats.total} chunks, ${stats.embedded} changed, ${stats.unchanged} unchanged, ${stats.deleted} deleted`);
  } finally {
    await db.end();
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main(process.argv[2]);
