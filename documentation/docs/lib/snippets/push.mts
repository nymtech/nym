// Local push: write this repository's records, snippets and OpenSpec
// specifications into a codex checkout.
//
//   node lib/snippets/push.mts --target <codex checkout> [--root <repo root>]
//
// Writes `snippets/<repo>/`: the snippet files, {prose,code,diagram,model}.jsonl,
// pages.json (each snippet id to its page and anchor on the docs site) and
// manifest.json with the source commit and the enforced list. Writes
// `openspec/<repo>/specs/` (each spec file as it is) and
// `records/<repo>/openspec.jsonl` (the requirement records, with their authored
// edges) through `writeOpenspec`. Writes `specifications/<repo>/`, a copy of
// `docs/specs/` at the repository root, through `writeSpecifications`, which
// checks the tree against the codex taxonomy first. Each target is replaced in
// full, so a deleted or renamed snippet, specification or page leaves codex.

import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import type { Snippet } from '../retrieval/types.ts';
import { openRepo, pageLinks, sitePages } from './repo.mts';
import { buildAll } from './records.mts';
import { codeCitations } from './extract.mts';
import { writeOpenspec } from '@nymproject/retrieval-indexer/openspec';
import { checkSpecifications, writeSpecifications } from '@nymproject/retrieval-indexer/specifications';

const git = (root: string, ...args: string[]): string => execFileSync('git', ['-C', root, ...args], { encoding: 'utf-8' }).trim();

const jsonl = (records: Snippet[]): string => records.map((r) => JSON.stringify(r)).join('\n') + (records.length ? '\n' : '');

async function main(argv: string[]): Promise<void> {
  const at = (name: string): string | null => { const i = argv.indexOf(`--${name}`); return i === -1 ? null : argv[i + 1] ?? null; };
  const targetArg = at('target');
  if (!targetArg) throw new Error('--target <codex checkout> is required');
  const target = path.resolve(targetArg);
  const root = at('root');
  const repo = openRepo(root ? path.resolve(root) : undefined);

  // The manifest names HEAD, so the pushed files must be the files of HEAD.
  // The cited source files are read by extractCode, so they must match HEAD too.
  const sources = [...new Set(codeCitations(repo).map((c) => c.id.slice(repo.repo.length + 1, c.id.indexOf('#'))))];
  const dirty = git(repo.root, 'status', '--porcelain', '--untracked-files=all', '--', path.relative(repo.root, repo.snippets), path.relative(repo.root, path.join(repo.dir, 'edges.json')), path.relative(repo.root, sitePages(repo, 'docs')), 'openspec/specs', 'docs/specs', ...sources);
  if (dirty) throw new Error(`commit or remove these changes first, or the push will not match HEAD:\n${dirty}`);

  const built = await buildAll(repo);
  const { errors } = built;
  if (errors.length) throw new Error(`the records have errors; run records.mts:\n${errors.join('\n')}`);
  const docsSpecs = path.join(repo.root, 'docs', 'specs');
  const specErrors = checkSpecifications({ dir: docsSpecs, repo: repo.repo, label: 'docs/specs' }).errors;
  if (specErrors.length) throw new Error(`docs/specs/ has errors; run retrieval-openspec specs check:\n${specErrors.join('\n')}`);

  // snippets/<repo>/: replaced in full.
  const snippetsOut = path.join(target, 'snippets', repo.repo);
  fs.rmSync(snippetsOut, { recursive: true, force: true });
  fs.cpSync(repo.snippets, snippetsOut, { recursive: true });
  fs.writeFileSync(path.join(snippetsOut, 'prose.jsonl'), jsonl(built.prose));
  fs.writeFileSync(path.join(snippetsOut, 'diagram.jsonl'), jsonl(built.diagram));
  fs.writeFileSync(path.join(snippetsOut, 'code.jsonl'), jsonl(built.code));
  fs.writeFileSync(path.join(snippetsOut, 'model.jsonl'), jsonl(built.model));
  const links = Object.fromEntries([...pageLinks(repo, 'docs')].sort(([a], [b]) => (a < b ? -1 : 1)));
  fs.writeFileSync(path.join(snippetsOut, 'pages.json'), `${JSON.stringify(links, null, 2)}\n`);
  const commit = git(repo.root, 'rev-parse', 'HEAD');
  fs.writeFileSync(path.join(snippetsOut, 'manifest.json'), `${JSON.stringify({ repo: repo.repo, github: repo.manifest.github, commit, enforced: repo.manifest.enforced ?? [] }, null, 2)}\n`);

  // openspec/<repo>/specs/ and records/<repo>/openspec.jsonl: replaced in full.
  const openspec = writeOpenspec({
    repo: repo.repo,
    specsDir: path.join(repo.root, 'openspec', 'specs'),
    enforced: repo.manifest.enforced ?? [],
    target,
    refs: new Map(built.requirement.filter((r) => r.refs.length).map((r) => [r.id, r.refs])),
  });

  // specifications/<repo>/: replaced in full.
  const specifications = writeSpecifications({ repo: repo.repo, dir: docsSpecs, target });
  for (const warning of specifications.warnings) console.warn(`warning: ${warning}`);

  console.log(`snippets/${repo.repo}/: ${built.prose.length} prose, ${built.diagram.length} diagram, ${built.code.length} code, ${built.model.length} model records, ${Object.keys(links).length} page links; commit ${commit.slice(0, 10)}`);
  console.log(`openspec/${repo.repo}/specs/: ${openspec.specs} specifications; records/${repo.repo}/openspec.jsonl: ${openspec.records} requirements`);
  console.log(`specifications/${repo.repo}/: ${specifications.pages} pages`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main(process.argv.slice(2));
}
