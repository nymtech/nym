// Local push: write this repository's records, snippets and OpenSpec
// specifications into a codex checkout (design D20, task 13.3).
//
//   node lib/snippets/push.mts --target <codex checkout> [--root <repo root>]
//
// Writes `snippets/<repo>/`: the snippet files, {prose,code,diagram,model}.jsonl,
// pages.json (each snippet id to its page and anchor on the docs site) and
// manifest.json with the source commit. Writes `openspec/<repo>/specs/`: each
// `openspec/specs/<spec>/spec.md` as it is. Each target is replaced in full, so
// a deleted or renamed snippet or specification leaves codex. codex holds no
// pages, so the push writes nothing else.

import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import type { Snippet } from '../retrieval/types.ts';
import { openRepo, pageLinks, sitePages } from './repo.mts';
import { buildAll } from './records.mts';

const git = (root: string, ...args: string[]): string => execFileSync('git', ['-C', root, ...args], { encoding: 'utf-8' }).trim();

const jsonl = (records: Snippet[]): string => records.map((r) => JSON.stringify(r)).join('\n') + (records.length ? '\n' : '');

/**
 * Copy each <spec>/spec.md under `from` to `to`, and return the spec names.
 * Fails on a spec that the codex checks would refuse: one with no Requirements
 * section or no requirement.
 */
function copySpecs(from: string, to: string): string[] {
  const specs = fs.existsSync(from)
    ? fs.readdirSync(from, { withFileTypes: true }).filter((e) => e.isDirectory() && fs.existsSync(path.join(from, e.name, 'spec.md'))).map((e) => e.name).sort()
    : [];
  const empty = specs.filter((spec) => {
    const text = fs.readFileSync(path.join(from, spec, 'spec.md'), 'utf-8');
    return !/^## Requirements\s*$/m.test(text) || !/^### Requirement:/m.test(text);
  });
  if (empty.length) throw new Error(`these specs have no "## Requirements" section or no "### Requirement:" block, so codex would refuse them: ${empty.join(', ')}`);
  for (const spec of specs) {
    fs.mkdirSync(path.join(to, spec), { recursive: true });
    fs.copyFileSync(path.join(from, spec, 'spec.md'), path.join(to, spec, 'spec.md'));
  }
  return specs;
}

async function main(argv: string[]): Promise<void> {
  const at = (name: string): string | null => { const i = argv.indexOf(`--${name}`); return i === -1 ? null : argv[i + 1] ?? null; };
  const targetArg = at('target');
  if (!targetArg) throw new Error('--target <codex checkout> is required');
  const target = path.resolve(targetArg);
  const root = at('root');
  const repo = openRepo(root ? path.resolve(root) : undefined);

  // The manifest names HEAD, so the pushed files must be the files of HEAD.
  const dirty = git(repo.root, 'status', '--porcelain', '--untracked-files=all', '--', path.relative(repo.root, repo.snippets), path.relative(repo.root, sitePages(repo, 'docs')), 'openspec/specs');
  if (dirty) throw new Error(`commit or remove these changes first, or the push will not match HEAD:\n${dirty}`);

  const built = await buildAll(repo);
  const { errors } = built;
  if (errors.length) throw new Error(`the records have errors; run records.mts:\n${errors.join('\n')}`);

  // snippets/<repo>/: replaced in full.
  const snippetsOut = path.join(target, 'snippets', repo.repo);
  fs.rmSync(snippetsOut, { recursive: true, force: true });
  fs.cpSync(repo.snippets, snippetsOut, { recursive: true });
  fs.writeFileSync(path.join(snippetsOut, 'prose.jsonl'), jsonl([...built.prose, ...built.requirement].sort((a, b) => (a.id < b.id ? -1 : 1))));
  fs.writeFileSync(path.join(snippetsOut, 'diagram.jsonl'), jsonl(built.diagram));
  fs.writeFileSync(path.join(snippetsOut, 'code.jsonl'), jsonl(built.code));
  fs.writeFileSync(path.join(snippetsOut, 'model.jsonl'), jsonl(built.model));
  const links = Object.fromEntries([...pageLinks(repo, 'docs')].sort(([a], [b]) => (a < b ? -1 : 1)));
  fs.writeFileSync(path.join(snippetsOut, 'pages.json'), `${JSON.stringify(links, null, 2)}\n`);
  const commit = git(repo.root, 'rev-parse', 'HEAD');
  fs.writeFileSync(path.join(snippetsOut, 'manifest.json'), `${JSON.stringify({ repo: repo.repo, github: repo.manifest.github, commit }, null, 2)}\n`);

  // openspec/<repo>/specs/: replaced in full.
  const specsOut = path.join(target, 'openspec', repo.repo, 'specs');
  fs.rmSync(specsOut, { recursive: true, force: true });
  const specs = copySpecs(path.join(repo.root, 'openspec', 'specs'), specsOut);

  console.log(`snippets/${repo.repo}/: ${built.prose.length} prose, ${built.requirement.length} requirement, ${built.diagram.length} diagram, ${built.code.length} code, ${built.model.length} model records, ${Object.keys(links).length} page links; commit ${commit.slice(0, 10)}`);
  console.log(`openspec/${repo.repo}/specs/: ${specs.length} specifications`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main(process.argv.slice(2));
}
