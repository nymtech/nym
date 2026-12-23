// Coverage report: for each requirement record, the
// threat-model entities it links to and the records that realise it. A consumer
// that judges a statement needs to see where the graph is empty. The code of a
// requirement with an `r[<id>]` line comes from Tracey (documentation/TRACEY.md).
//
//   node lib/snippets/coverage.mts [--list]

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { openRepo } from './repo.mts';
import { buildAll } from './records.mts';
import type { Snippet } from '../retrieval/types.ts';

export interface CoverageLine {
  id: string;
  spec: string;
  /** The threat-model ids the requirement links to. */
  threatModel: string[];
  /** The ids of the records that realise it, and the `file:line` of each `impl` marker. */
  realisedBy: string[];
}

type Records = Record<'requirement' | 'prose' | 'code' | 'model', Snippet[]>;

/** One line for each requirement. */
export function coverage({ requirement, prose, code, model }: Records): CoverageLine[] {
  const all = [...prose, ...requirement, ...code, ...model];
  return requirement.map((r) => ({
    id: r.id,
    spec: String(r.meta.spec),
    threatModel: r.refs.filter((x) => x.id.includes('/threat-model/')).map((x) => x.id),
    realisedBy: all.filter((o) => o.refs.some((x) => x.id === r.id && x.rel === 'realises')).map((o) => o.id),
  }));
}

interface Rule { id: { base: string }; coverage: { implRefs: { file: string; line: number }[] }[] }

/** The `file:line` of each `impl` marker, by requirement number. */
function tracedCode(root: string, specs: Set<string>): Map<string, string[]> {
  const ids = [...specs].flatMap((s) => [...fs.readFileSync(path.join(root, 'openspec', 'specs', s, 'spec.md'), 'utf-8').matchAll(/^r\[(.+)\]$/gm)].flatMap((m) => m[1] ?? []));
  if (!ids.length) return new Map();
  const rules = JSON.parse(execFileSync('tracey', ['query', '--json', 'rule', ...ids], { cwd: root, encoding: 'utf-8' })) as Rule[];
  return new Map(rules.map((r) => [r.id.base, r.coverage.flatMap((c) => c.implRefs.map((x) => `${x.file}:${x.line}`))]));
}

async function main(argv: string[]): Promise<void> {
  const repo = openRepo();
  const built = await buildAll(repo);
  if (built.errors.length) throw new Error(`the records have errors; run records.mts:\n${built.errors.join('\n')}`);
  const lines = coverage(built);
  const traced = tracedCode(repo.root, new Set(lines.map((l) => l.spec)));
  for (const l of lines) l.realisedBy.push(...(traced.get(path.basename(l.id)) ?? []));
  const linked = lines.filter((l) => l.threatModel.length).length;
  const realised = lines.filter((l) => l.realisedBy.length).length;
  const chains = lines.filter((l) => l.threatModel.length && l.realisedBy.length).length;
  if (argv.includes('--list')) {
    for (const l of lines) console.log(`${l.id}  threat-model: ${l.threatModel.join(', ') || 'none'}  realised by: ${l.realisedBy.join(', ') || 'none'}`);
  }
  const bySpec = new Map<string, { n: number; linked: number }>();
  for (const l of lines) {
    const s = bySpec.get(l.spec) ?? { n: 0, linked: 0 };
    s.n++;
    if (l.threatModel.length) s.linked++;
    bySpec.set(l.spec, s);
  }
  console.log(`${lines.length} requirements: ${linked} link to a threat-model entity, ${realised} have a record that realises them, ${chains} complete chains (code -> requirement -> threat model)`);
  console.log(`specs with a link: ${[...bySpec].filter(([, s]) => s.linked).length} of ${bySpec.size}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main(process.argv.slice(2));
}
