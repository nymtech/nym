# Design: codex snippets

## Context

Three things exist today, and no link exists between them:

- codex (`nymtech/codex`), a Nextra 4 site whose content is a hand copy. This change makes codex an archive with no site (D20).
- The docs retrieval layer in `documentation/docs/lib/retrieval/`: a heading chunker for Markdown (`chunker.mjs`), a line-regex chunker for code (`code-chunker.mjs`), and the `Chunk` type.
- The `add-shared-retrieval-index` change, which moves the code chunker to tree-sitter (decision 10). In it, each public producer repository upserts its own shard to the public store (decision 3).

The author measured codex on 2026-10-13: it has 363 Nym network pages. Those pages hold 83 `mermaid` blocks, 24 Rust fences on 12 pages, and 1,845 links to a codex route. The fences hold whole items, methods in `impl` and `trait` blocks, parts of a function body, and one formula.

`add-shared-retrieval-index` is on the branch `max/shared-mcp` and is not in this branch. Tasks 2.2, section 6, and 13.6 depend on it.

## Decisions

### D1: A person authors each prose and diagram snippet as its own file, and a page imports them

A prose snippet is an MDX file (`.mdx`). Its body has at most one heading, on the first line, with an explicit anchor. A diagram snippet is a `.mmd` file. A page is an MDX file with a `# ` title line, an import line for each prose snippet, and one tag for each import.

The alternative keeps the page as the authored file and derives snippets from its headings. It needs no migration. This design rejects it because the goal is to build more than one site from one pool of content. With pages that import snippets, a second site is a second set of pages and copies no prose. If the tools derive snippets from the page, the page file stays the owner of the text, and each new site competes with it.

The cost is the migration and a harder review. D9 and D10 answer both.

A source whose format a different tool owns stays a whole file: `openspec/specs/*/spec.md`, TypeDoc output, autodoc output. An adapter derives records from those (tasks section 7). The record format is the same, so a consumer cannot tell an authored snippet from a derived one.

### D2: Four kinds, one record

`prose`, `code`, `diagram`, `model`. One `Snippet` interface holds all four (`documentation/docs/lib/retrieval/types.ts` has the full type). A record holds content and no fact about a site or a push. It has no URL, no page title, and no commit. A URL and a page title differ for each site that shows the snippet. If each record holds a commit, each push rewrites each line of each file. The indexer builds a `Chunk` from a record and the pages of the site it serves. `source` comes from `repo` and `kind`. `heading` comes from the snippet `title`. `title` and `url` come from the first page in path order that imports the snippet. `text` comes from `body`, with the title of its target in place of each citation tag.

The alternative, a type for each kind, gives a consumer four loaders for no gain. The fields that differ (`lang`, `lines`) are optional in one type.

### D3: The id of an authored snippet is its file path

| Kind | Id |
|---|---|
| Prose, diagram | `<repo>/<path under snippets/, no extension>` |
| Code | `<repo>/<source file path>#<symbol>`; a method is `Type::method` |

A path is an id that git already tracks: a rename shows as a rename, and a heading edit does not change the id. The import path in a page is `@snippets/` plus the id plus `.mdx`, so the page shows the id. The anchor of a section on a page is the last part of the id. The heading holds it in the Nextra custom id syntax (`## Title [#name]`), so a heading edit keeps each link to the section. This design rejects a slug of the heading as the id, because a wording change then breaks each page and each link that names the snippet.

A code id has `#` and a file extension. The other kinds have neither, so the id spaces do not collide. If a `.mdx` file and a `.mmd` file have one stem in one directory, they share an id, and the extractor fails. `~` stays reserved for the indexer's split of an oversized body.

### D4: A body has one heading at most, and imports and cites no prose

A prose body has at most one heading, on its first line. The heading holds an explicit anchor that is the file name. The heading text is the record `title`. A body with no heading, such as the first section of a page, has a `title` in its frontmatter. For the first section, that is the page title, and the check fails when it differs from the `# ` line of the page that imports it. A body with a heading has no `title` in its frontmatter, so the title has one source. A second heading fails the check. The record `body` is the text below the heading.

The heading level is part of the snippet, so a snippet has the same level on each page that imports it. A body can cite code and diagram snippets with `<Snippet id>`. It imports no file and cites no prose snippet. The page is the one place that orders prose, and the rule removes cycles.

One snippet is one retrieval chunk if its body does not pass 2,400 characters, the indexer's split size. A body that passes it gets a warning. 59 of the 2,198 sections in the Nym network pages pass it today. A snippet with a heading and no text is legal, for a heading that groups the sections below it.

A link names a snippet id (`[text](snippet:<id>)`) and no route. The site resolves it to the route and anchor of the page that imports the target on that site (D9). It fails on a target that no page of that site lists. The record keeps the id form. This design rejects a route in the body. 1,845 links in the Nym network pages start with a codex route. That route is wrong on any other site and has no meaning in the index. The tools add a `relates-to` edge for each link.

Each prose and diagram snippet is in use in its own repository. Either a page imports it, or a prose snippet that a page imports cites it. A diagram is in use through the second path. This rule gives each snippet a page on the docs site (D18), and no unused file stays in the repository.

### D4b: A `model` kind for typed data models. The threat model is the first, and a diagram is a view of a scenario

A model is a named set of typed entities with references by id. The threat model is the first model and not the only one. A motivation model, which states the stakeholders, drivers, goals, and principles behind the network, is the next one (placeholders P23 and P24). Each model has entity types, typed data, an adapter that writes records, integrity rules, and views. Edges between models use the one relation list, so a threat-model property can `realises` a goal of the motivation model. This design does not give each model its own record kind: the record shape is the same, and `meta.data` holds the part that differs.

The rest of this decision describes the threat model.

The threat model is typed data in `documentation/docs/lib/privacy-model/`: actors, vectors, properties, scenarios, invariants, with references by id. Each entity becomes one record of kind `model`. The record builder evaluates the TypeScript modules with `lib/retrieval/ts-data.mjs`. It writes a text projection into `body`, the evaluated entity into `meta.data`, and the references in the data into `refs`. The id comes from the id in the data: `<repo>/threat-model/<entity type>/<id>`.

An animated network diagram renders from the `paths` or `topology` of a scenario. The same scenario holds the verdict matrix and the per-actor assessment. This design rejects a record for the diagram alone. Such a record separates the picture from the claims, and a reader searches for the claims. A citation names the view, `<Snippet id view="diagram">`, and the `<Snippet>` server component (D9) maps each view to the existing component.

The source stays TypeScript. This design rejects a move to JSON files. The type checker covers the modules today, and three topology builders in `topologies.ts` are functions. A measurement shows that all 14 scenarios serialise to JSON after evaluation with no loss.

The projection extends `lib/retrieval/projections.mjs`, which already projects the actors, vectors, properties, and the generic scenarios. It adds the route hops, the worked examples (their scenarios, L1 actors, and invariants), and the comparison matrix. The record builder replaces the regex in `mdx.mjs` that finds one generic scenario on each page.

This repository holds the one source. codex holds an older copy of the data and of some view components. codex took them from the docs before later updates. codex deletes `lib/privacy-model/threat-model.ts`, the older `NetworkDiagram`, and its other view components with its app (D20), and holds `model.jsonl`. A site renders a model record with the docs view components. A small server component reads the record by id with `node:fs`. It passes `meta.data` to the client view, so the compiled page does not hold the data.

An integrity check runs with the record builder. It has three rules. Each referenced id exists. Each scenario has an assessment for each spine actor or is on an exception list in the adapter. A verdict has one source. A measurement today shows that no verdict contradicts another. The matrix has 16 verdicts that are absent from the per-actor assessment, and `end-to-end` has no L2 assessment. The last one goes on the exception list with a note. This change does not alter the model content.

A scenario projection can pass 2,400 characters (6 of 14 do as JSON). The indexer splits it as it splits any oversized body. This design keeps one record for each scenario, because the id that pages cite is the scenario.

The four deep-dive animations (`PacketAnatomy`, `MixnetDeepDive`, `DvpnCoverTraffic`, `SurbDirectory`) hold their content in component code. Each one gets a typed data module first, then joins the model as an entity type.

### D4c: Edges are typed, and the relations are a closed list

`refs` is a list of `{ id, rel }`. The tools write `cites` for each citation in a body, `relates-to` for each `snippet:` link, and the model relations from the data. An author adds edges in the frontmatter of a prose snippet, as a plain id (which means `relates-to`) or as an object with a relation. The record builder normalises each entry to the object form, removes duplicates, and sorts by id then relation.

The first list is `cites`, `relates-to`, `depends-on`, `realises`, `specialises`, `observes`, `mitigates`, `assessed-against`. It takes its ideas from the ArchiMate 3.2 relationship set and the UML relationships and copies neither. The list leaves out composition and flow: a page groups snippets, and route hops are inside one scenario record. A relation joins the list when it has a stated meaning and one real edge.

The list of relations is the `RefRel` type. This design rejects an open vocabulary. Two spellings for one meaning split the graph, and no tool can tell a new relation from a typo. The name of the field is `rel`, because `kind` is the snippet kind in the same record.

A code record and an adapter record have no frontmatter, so their authored edges are in `.nym-codex/edges.json` as `{ from, to, rel }`. Without this file, an author has no place to write a `realises` edge from code to a requirement.

The tools write a coverage report. For each requirement, the report shows if it has an edge to a property, actor, or vector. It also shows if a code item has an edge to that requirement. A consumer that judges a statement needs to know where the graph is empty.

An edge to an id with no snippet fails the check in the source repository. The codex checks (D20) check an edge to a second repository, because all records are present there.

### D4d: Removed

Records have no aspect field. The graph uses the kind and the typed edges.

### D4e: The index uses the edges in two ways, and a labelled query set judges them

The present embedding models read the text of one chunk alone, so an edge has an effect on a vector only if the text holds it. Two mechanisms use the structure:

1. Context in the embedded text. The chunker puts the page title and the heading in front of each chunk today. The indexer adds the titles of the snippets that this one `realises` or is `assessed-against`. A public record has no edge to a record that is not public (D11), so a chunk in the public store gets public titles only.
2. Edge expansion at query time. After the vector search, the server follows `realises`, `mitigates`, and `assessed-against` edges from each hit and returns the linked requirement and motivation snippets with it.

This design does not assume that either mechanism helps. Task 0.1 labels a set of "why" questions and a set of developer questions against the chunks that exist before any file moves. Task 0.2 records the baseline. Task 6.5 measures each mechanism on and off against the same sets. The measure is recall of labelled chunks. A cosine score does not work as the measure, because a prefix changes cosine scores by itself.

The cache key of an embedding stays as it is today: the model, the dimension, and the hash of the full embedded text (`embedChunks` in `lib/retrieval/embed.mjs`). The record `hash` covers the body alone, and the prefix also depends on the titles of linked snippets. So the indexer must not use the record `hash` as the cache key, or a stale vector stays after a linked title changes.

### D5: Code is found by symbol with tree-sitter

A citation names a file and a symbol. The extractor parses the file and returns the item with that name, with its doc comments and attributes.

- This design rejects line ranges: an edit above the range moves it, which is the drift this change removes.
- This design rejects region markers for now: they put documentation concerns into product code. Some fences show part of a function body. Those cite the whole function.
- This design rejects the line-regex chunker: it finds column-0 items, and some fences are methods.

The parser is one module with one function: file text and language in, a list of `{ name, qualifiedName, kind, startLine, endLine }` out. The shared index code chunker calls the same function for all items. The extractor calls it and filters to the cited ones.

Ambiguity is an error. If a symbol matches two items in one file, the extractor fails and lists the candidates. The author then qualifies the citation.

The qualifier rules (task 2.3, P7), from the cases in `fence-audit.md`. The qualified name of an item is its path inside the file: `module::Type::method` for a method in `impl Type`, inside `mod module`. A method in `impl Trait for Type` is `<Type as Trait>::method`, the fully qualified form of Rust, and it also answers to `Type::method`. A citation names a suffix of that path, and the suffix must match one item: `ClassicPeriodicAllowance::try_update_state` names one of the three `try_update_state` methods in `nym-pool-contract/src/types.rs`, and `<Allowance as From<BasicAllowance>>::from` one of four `from` methods. A trait-impl method also answers to the last segment of the trait path (`<W as Display>::fmt` for `impl fmt::Display for W`), and the type and trait are compared with whitespace collapsed. A leading `crate::`, `self::`, or `super::` in an impl type is not part of the path. A trait method is `Trait::method`, a trait associated type is `Trait::Assoc`, a function in an `extern` block is named as if it were outside the block, and a module is its name. The range of an item takes the doc comments (`///`, `/** */`) and attributes directly above it; a blank line or a plain `//` comment ends that run, on purpose, so a detached comment never joins an item (rustdoc joins across both). Each of the 33,488 items in the repository's tracked `.rs` files resolves by its own qualified name. Still open: `cfg` variants of one item give two matches, and the citation has no form to choose one.

The qualifier is part of the id and of the body file name. So the code id form is provisional until task 2.3 fixes these cases. The first case is a module path in the name. The second is two trait impls with one method name (`Display::fmt` and `Debug::fmt` on one type). The third is `cfg` variants of one item (`network.rs` has six `#[cfg(feature = "env")]` items). The fourth is the `const`, `static`, `type`, and `impl` kinds. The fifth is an item that a macro generates. Such an item is not in the syntax tree, so no citation can name it as an item.

### D6: A citation is the request to extract

The manifest holds the repository name and its GitHub URL, and no list of symbols. The extractor scans each prose snippet for code citations and extracts what it finds. If the manifest holds a second list of symbols, a person must keep that list in agreement with the prose.

A citation that does not resolve fails the run with the snippet path and line. This is the drift check. The same rule covers a page that imports a file that does not exist, and a page that holds prose of its own.

### D7: The source repository commits authored files and no generated output

In this repository the directory is `documentation/docs/.nym-codex/` (P22, D18), and every `.nym-codex/` path below is under `documentation/docs/`.

```
.nym-codex/
  manifest.json
  edges.json
  snippets/**/<name>.mdx | <name>.mmd     authored
```

The pages that import the snippets are the pages of the docs site, under `documentation/docs/content/` (D18).

The PR check runs the extractor and posts one comment on the PR. The comment shows each code excerpt that changes, as a diff, and the pages that show it. A reviewer sees the excerpt change in the PR that changes the code. The check fails on an error, such as a citation that does not resolve. The push job extracts the bodies again at the merged commit, and `code.jsonl` in codex keeps their history.

The alternative is to commit the extracted bodies and a lock file, and to have the PR check write both back to the branch. This design does not take it, for three reasons. Committed bodies are a second copy of source code in the tree. Each Rust PR that touches a cited item gets a bot commit. A suffix such as `.txt`, which keeps tools from reading the copies as source files, also removes the syntax highlight, which is the reason to show the diff. The comment gives the same review signal with no copy. This is a detail to look at again when the broad design is complete.

`generate-code-index.mjs` walks the `ROOTS` list alone and cannot reach `.nym-codex/`. The shared index walk reaches it through its plain Markdown walk (`docs.kind: 'markdown'`, `roots: ['.']`). Without an exclusion, that walk reads each prose snippet as a page. The walk is spike code today and is in no branch of this repository. The shared indexer package gets it in `add-shared-retrieval-index` task 3.1, and its exclusion patterns gain `.nym-codex` (task 2.8).

The indexer does not embed a code record as a chunk. If the indexer embeds a code record, that copy competes with the item that the broad code index already holds. The `cites` edge marks the item as one that a person explains.

The source repository does not commit full records. The authored files are the source for prose and diagrams, and a committed record is a second copy. The push job writes the records into codex.

No committed file and no record holds the source commit. The push job writes it once, in `snippets/<repo>/manifest.json` in codex.

### D8: The push replaces the repository's paths in full

The push job runs the extractor at the merged commit, builds the records, and writes the commit to `snippets/<repo>/manifest.json`. It replaces `snippets/<repo>/` in codex with the snippet files, the records, and the link map, `openspec/<repo>/specs/` with the repository's OpenSpec specifications as they are, and `records/<repo>/` with the requirement records of those specifications. It writes no other path: codex holds no pages (D20). Git computes the diff. An append-only push leaves deleted and renamed snippets behind.

Records in codex are JSON Lines: `prose.jsonl`, `code.jsonl`, `diagram.jsonl`, `model.jsonl`, one record on each line, sorted by id. Requirement records are not in `prose.jsonl`: the push writes them to `records/<repo>/openspec.jsonl`, and codex checks them against the pushed specifications (D20). A changed snippet is a one-line diff, and `JSON.parse` on each line is the whole loader. Limit: one file holds all prose for a repository, a few megabytes at the present size. Split by top-level directory if a file passes about 20 MB.

Before it pushes, the job reads `.github/snippet-owners.json` from the codex default branch. It stops with no push when its repository is not on that file as public (D11). So records of a repository that is not public never reach codex, not even on a branch. The job then commits on the codex default branch, pushes the commit as a branch, and fast-forwards the default branch to that commit when the codex checks pass on it (D20). So the default branch gets the commit that the checks saw. When the default branch moves before the fast-forward, the job puts its change on the new default branch and runs the checks again. It opens no pull request, because GitHub keeps the `refs/pull/*` ref of a pull request after its branch is deleted. The job deletes the branch at the end, whether the checks pass or fail. A record with a wrong id prefix, an edge to an id that no repository provides, or a path outside the pusher's directory fails the checks, so a broken push does not reach the default branch.

Three rules cover the failure cases. The job runs one at a time (a concurrency group), so two pushes of this repository cannot interleave. It reads the commit in the codex manifest. It stops if that commit is not an ancestor of the commit it pushes. So the content of an older commit cannot replace the content of a newer one. The PR check in this repository runs the record build, the page check, link resolution, and the per-snippet compile. So a fault in this repository shows before the merge, and the codex checks find only faults across repositories.

A rename or a delete here can break a page of a rendering site that reads codex, and this repository cannot see that page. The rendering site reads a pinned commit (D21), so its deployed pages do not change. Its build finds the fault when it moves its pin. An alias list for moved ids is a follow-up for the time when such a site exists.

### D9: A site builds the pages as they are, and a server component renders citations

A site builds each page from its file. The docs site is the site of this repository (D18). A page imports snippet files with the alias `@snippets`, which points to the snippet files: `.nym-codex/snippets/` in this repository, or `snippets/` in a codex checkout for a site that reads codex (D21). The site sets the alias as a `tsconfig.json` `paths` entry, which Next applies under Turbopack and under webpack. A `turbopack.resolveAlias` key did not reach the subpaths of the alias. Nextra 4.6.1 compiles any imported `.mdx` file with its own loader under both bundlers. It adds the headings of each imported file to the table of contents of the page (`remark-headings`). The search index reads the built HTML. So a site needs no step that writes pages, and no generated directory. The snippet files are outside the page root, so Nextra does not route them as pages.

A server component, `<Snippet id>`, reads the record by id and renders it. A code citation becomes a fenced block with a caption that links to the GitHub permalink (manifest commit, `path`, `lines`). A diagram citation becomes a Mermaid diagram, and a model citation becomes the component of its view. An `a` override in `mdx-components` resolves each `snippet:` link from the link map, and fails on a target that is not in the map. The link map maps each snippet id to a page path and anchor, from the import lines of the pages. In codex, the push job writes the map of each repository as `snippets/<repo>/pages.json`. The merged maps are also the data for the check of edges to a second repository (task 6c.3). Citations hold no headings, so the table of contents needs no compile-time step for them. The design rejects a remark plugin for this job: Turbopack passes loader options as data, so a function remark plugin does not run under the Turbopack build, which is the build that CI and the deploy run.

The page frontmatter keeps the SEO fields of the docs pages (`title`, `description`, `schemaType`, `section`, `lastUpdated`), which `app/(docs)/seo.ts` reads, and a page can add more. Nextra reads metadata from the page file alone, so snippet frontmatter does not reach the page metadata. An edit to a snippet does not change the page file, so `lastUpdated` and the JSON-LD `dateModified` go stale unless the site build takes the newest commit date of the page file and the snippet files it imports. That step belongs to the site build, because codex holds no pages.

The page check fails on a page that holds content other than frontmatter, one `# ` line, import lines, and tags of those imports. Content with no snippet has no id and does not reach the index. The check also fails on two snippets with one anchor on one page. The anchor is the last part of the id, and a page that imports snippets from two directories can repeat it.

The design rejects a JSON recipe for each page and a build step that writes `.mdx` pages from recipes and records. That step adds a generated directory, a watch mode for `next dev`, and a second form of each page that a reviewer must print to read. Imports give the same pages with none of these. The cost is that a snippet has the same heading level on each hand-made page, and a site needs the snippet files to import them. A generated view (D16) composes records and sets its own heading levels.

### D10: A tool does the migration, and a round trip checks it

`split` takes an existing page and writes the snippet files and a page that imports them. It cuts at `##` to `####` (the cut `chunker.mjs` makes). It writes the content before the first heading as a snippet with no heading and with a frontmatter `title` from the page title. It moves each `mermaid` block into a `.mmd` file and puts a citation in its place. It names each file from the `github-slugger` slug of its heading, and writes that slug as the explicit anchor of the heading. It keeps a heading with no text below it as a snippet with a heading alone. The heading split in `chunker.mjs` drops those, so `split` cannot call it unchanged. Last, `split` converts each link to a codex route into a `snippet:` link.

There are two checks. The first is a round trip: put the text of each snippet in place of its import, write the result over the original page in a codex checkout at the commit before the split, and run `git diff`. `split` also moves each `mermaid` block and rewrites each route link, so the round trip reverses both: it puts each `.mmd` file back as a fence in place of its citation, and it writes each `snippet:` link back as its route from the link map. The anchors that `split` adds are the one expected difference. An empty diff, apart from whitespace, proves the split lost nothing. The second compiles each snippet body alone with Nextra's `compileMdx`. The round trip cannot see a cut through a JSX element, because the broken parts join back to a correct page. The compile can. Rust fences stay in place through this step. D5 replaces them after.

The 363 Nym network pages have no JSX element, no `import` outside a code fence, no heading below level 4, and no frontmatter. Each page has its title as a `# ` line, and the line stays in the page. `split` copies the frontmatter of a page unchanged, so a docs page keeps its SEO fields. So the heading cut is safe for the pilot. The docs site pages hold JSX elements, imports, and exports. D18 gives the rules for them.

`split` does not change a section so that a reader can understand it without the rest of its page. Task 4b.1 adds a lint for backward references, as a warning until stage 3 ends (D13), and people fix sections over time. A split page that nobody has fixed yet renders as it did before.

### D11: codex is public

A snippet has no visibility field. codex is public: a public repository pushes to codex, and a repository that is not public pushes nothing to codex and holds no codex credential. This design rejects a flag on each record, because one wrong value publishes content that is not public. Private content is in a separate store, and the public store and codex hold no private row. The indexer decides by producer repository, not by record.

One file holds the list of public repositories: `.github/snippet-owners.json` in codex (D20). Each entry gives an owned path, its owner, and `visibility: public`. The push job, the codex checks, and the indexer read this one file. The codex write credential of a producer names one repository (task 4.4). The codex checks fail when the repository in the branch name, the path, or the manifest differs from the repository of the credential that pushed the branch. So a pusher cannot claim the path of another repository.

Derived text takes the most restrictive visibility of its inputs. Derived text is prompted prose (D16) and the title prefix of a chunk (D4e). An edge from a public record to a record that is not public is not allowed in codex, because a public reader cannot resolve it and derived text would carry that content into public output.

codex is a private repository until it is ready, and then it becomes public. Its full history becomes public with it. So no record of a repository that is not public enters codex while it is private. From the first push, the push job checks the public list before it pushes (D8), and the codex checks (D20) reject a branch from a repository that is not on the list. Before codex becomes public, a person audits each ref (branches, tags, and `refs/pull/*`) and its full history for content that is not public.

### D12: The tools are `.mjs` next to the retrieval modules

`split` and the extractor reuse `mdx.mjs` (frontmatter) and the fence-aware heading scan from `chunker.mjs`. They are plain `.mjs` with types in `types.ts`, as the retrieval modules are. They stay in this repository for the pilot. The citation renderer (D9) is part of each site that renders snippets. A shared package for the tools and the renderer is a decision for the second source repository or the second rendering site (P17).

### D13: The corpus reaches the target form in stages, and each stage has a measure

The corpus does not meet the rules of this design today. A reader can understand about one section in five without the rest of its page. No OpenSpec requirement names a threat-model entity, and 1,845 links are routes. No spec defines the Sphinx packet format, client cover traffic, or the mix-node delay, so the most important code has no requirement to link to. These facts are an argument for the page as the unit of authoring, and the context file lists that alternative.

The decision is to keep the target and change the data in stages. The stages are baseline, move and split, mechanical enrichment, standalone pass, threat model, requirement linkage, index and MCP, first viewpoint, archetypes, and the docs site split. The archetype stage runs on the docs pages and does not wait for the split. A stage does not wait for the corpus to be clean: the tools report a missing edge as missing.

The rules that the corpus cannot meet at the start are warnings with a count. Each becomes an error when its stage ends: the standalone rule after stage 3, the link that each requirement must have after stage 5. If a rule is an error from day one, it blocks the first push.

The measures give two points where the design changes. If a retrieval mechanism shows no gain in stage 6, it stays off. If the standalone share stays far below 90% after stage 3, the page becomes the authored unit again. The tools then derive the records from headings, with no change to a consumer.

### D14: Inline source paths are checked

The Nym network pages name 1,085 distinct source paths in 2,300 places. The record builder checks that each path in inline code exists in the repository and reports each one that does not. This is a warning until stage 2 ends, then an error. A path check is weaker than a symbol citation and covers far more text.

### D15: Statements follow the Cloudflare model

A statement is one normative unit with a stable id: an OpenSpec requirement block, or one cell of the threat-model comparison matrix. Its record carries `level` (the strongest RFC 2119 keyword) and `status` (`approved` or `enforced`) in `meta`. Each statement starts as `approved`. A person promotes one to `enforced` with an explicit list in `.nym-codex/manifest.json`. This follows the Cloudflare engineering-standards system, which extracts MUST and SHOULD statements with stable slugs and blocks merges only on enforced ones.

The unit is the requirement block and not each sentence. An OpenSpec requirement block already has a title and scenarios that test it. A split at each sentence needs an id for each sentence. A new sentence then moves the ids of the sentences after it.

Each requirement title starts with a number: `NYM-REQ-NNNNN` in this repository, `NYM-VPN-REQ-NNNNN` in `nym-vpn-client`. The record id is `<repo>/openspec/<number>`, so a title edit or a move to another spec keeps the id. A lock file in each producer (`openspec/ids.lock.json`) holds the highest number given. A number is given once: a deleted requirement retires its number, and no requirement takes it again. A check fails on a number that two requirements share, or that is above the lock. The scheme and its check come from the NymVPN specifications (`openspec/scripts/check_ids.py`). The design rejects the slug of the title as the id, because a wording change then changes the id.

Each block states one claim: one condition and the behaviour it requires. Several MUST clauses that describe one action are one claim. The author splits a block that states more than one claim in the producer's `spec.md`, through an OpenSpec change: `MODIFIED` for the part that keeps the number, `ADDED` with no number for the rest. After the archive, the producer's id tool gives each added block the next number from the lock file, so two open changes cannot take one number. No tool splits a block, because a split by sentence moves the ids, and a tool cannot count claims. The codex checks warn on a block in which 4 or more sentences between the title and the first scenario hold an RFC 2119 keyword. Code spans do not count, and a line with no full stop counts as one sentence. The warning names the spec path and the requirement title, which starts with the requirement number. It does not fail the push. The enforced list stays in the producer's `.nym-codex/manifest.json`, and the push job copies it into `snippets/<repo>/manifest.json`.

Agents read statements before full text: a search returns statement records, and `get_section` returns the full requirement. This needs no new MCP tool.

This change stores `status` and builds no agent that reviews code against statements.

### D16: Viewpoints generate views from records

A viewpoint is a data file in the archive (D20). It names a stakeholder and the concerns, and for each page it gives the records to select (kind, facets), the edges to follow and their direction, the order, and the template. The terms come from ISO/IEC/IEEE 42010 and ArchiMate. The design does not use "observer", because the threat model uses that word for an adversary and `observes` is an edge relation.

The generator writes the pages of each view as Markdown files under `views/<viewpoint>/` in the archive. GitHub shows them, and renders their Mermaid blocks, so a person can read a view with no site. A model citation becomes its text projection or a Mermaid diagram in a view, because a Markdown file cannot hold a component. A rendering site, for example auditor docs, shows the files of a view as its pages, or renders the same selection with its own templates. A view composes records, not snippet files. A record `body` has no heading, so the template sets each heading level. Hand-made pages import snippet files. Both use the same ids, citations, and link map.

The generator uses three levels of text, and each level only where the one before it cannot do the job: deterministic selection and rendering, template sentences from record fields, and prompted prose. Prompted prose has four rules. The prompt is in the viewpoint, in git. The output is a prose record with `meta.generated` (the viewpoint, the hash of its prompt, the input ids, and their hashes). The generator makes it again when an input hash or the prompt hash changes, and the archive keeps the records in git so that a person reviews each new version once. A section with no input states that the corpus has no evidence, and the generator writes no text for it.

Each input of a view in codex is a public record. The codex checks fail on a view or a generated record whose `meta.generated` names an input id that no public `snippets/*/` provides. The first viewpoint is the per-spec face (decided 2026-12-10): one page for each OpenSpec specification, for an engineer, a reviewer, or an agent that explains code. A page holds a prompted introduction, the requirements in order with their scenarios, the code that realises each requirement, and the linked specifications. An assurance viewpoint for auditors comes after requirement linkage (task 6e.3). Who runs the generator, where its code lives, and the site that renders it are TBD(Max) (P27). Its measure is a regeneration test: generate the page of a specification whose component has a hand-made narrative page (the network monitor, the Node Status API, the gateway probe), and compare the claims, specs, and links in each, and the share that levels 0 and 1 make.

The design rejects views written by an agent from a free prompt at each build. Such text has no provenance, changes with no input change, and needs a new review each time.

### D17: Procedures follow an archetype, and the runbook lint checks it

An archetype is the form of the pages of one Diataxis type. It lists the sections of a page, maps each section to mdast nodes, and gives the constraints. This change defines two: `runbook` for a how-to page and `tutorial` for a tutorial page. A page states its type in a `diataxis` frontmatter field, and the linter reads it there. Reference and explanation pages have no archetype. The sections come from the DITA task topic. `documentation/docs/lib/archetypes/runbook.json` holds the runbook section table.

The main runbook constraints:

| Constraint | Reason |
|---|---|
| One `Steps` element for each procedure, and a page with more than one procedure puts each under its own section heading (depth 2 to 4) or in its own tab panel | 25 pages hold 75 `Steps` elements today. A procedure under a depth 3 section has its own heading, and tabs hold alternative procedures under one label each. |
| Each step is a heading inside `Steps`, one level below the section that holds the `Steps` (depth 3 under the title or a depth 2 section, depth 4 under a depth 3 section, never deeper), with no number in the text and an explicit anchor | `Steps` numbers each heading from depth 2 to 6 with a CSS counter, so a number in the text shows twice. The depth keeps the outline of the page: a step under a depth 3 section is not its sibling in the table of contents. A step deeper than 4 is not a cut for split, so a section at depth 4 moves to depth 3 first (37 of the 66 operator `Steps` elements sit under a depth 3 or 4 section). An explicit anchor keeps each link when a step is added above it, and the split keeps the same anchor. |
| A code block has a `lang` from a closed list (`sh`, `bash`, `toml`, `ini`, `json`, `yaml`, `nginx`, `csv`, `xml`, `html`, `rust`, `ts`, `text`, `ascii`), and only the meta keys that Nextra and `rehype-pretty-code` read. `shell` fails with `sh` as the fix | Shell has three names today. `bash` stays for scripts that use bash syntax. |
| A `<...>` token in a `code` or `inlineCode` node is a name in the placeholder list, unless it is a tag (see the token grammar below) | One value has at least six names today. The list is `placeholders.json`. Each entry holds the aliases of its value, so the linter names the fix for an alias. The first entries come from `data/csv/variables.csv`, and `variables.mdx` renders its table from the JSON, so the site and the linter read one list. |

A required section or a rule joins an archetype only with a count from the present pages. An optional section fixes only a name and a place.

The linter (the runbook lint) is a set of rules, one for each checked constraint, in `documentation/docs/lib/archetypes/` (D12). A rule is a plain function that walks the mdast and reports a fault with a node, a message, and an optional fix. The design does not use `unified-lint-rule` or `remark-lint`: the first only wraps such a function in a plugin, and the second adds comment-based disables that no page needs. The option `--assume how-to` checks every page in a directory as that type, so the baseline counts exist before task 9.10 adds the `diataxis` fields. A JSX element with children is not an unchecked component, because its children stay in the mdast. Six rules check the first version. The other constraints in the section tables are guidance for authors. The archetypes (`runbook.json`, `tutorial.json`) and the placeholder list (`placeholders.json`) are data files that the rules read. The command is `pnpm lint:runbooks` in `documentation/docs`. It prints each fault and a count for each rule, and exits non-zero only on a rule that is an error. The fixture tests are Vitest tests in the same directory, so the existing docs CI job runs them. Before the check, the linter puts each imported `.mdx` or `.md` file in place of its tag, at each level, because 10 of the 30 `.mdx` files that reach the operator pages come through another file. `inlineMdxPartials` in `lib/retrieval/mdx.mjs` already resolves nested imports and breaks cycles, but it works on text, so it loses the file and line of each node. The linter reuses its path resolution and splices the mdast instead. A TSX component on a how-to page hides its procedure from the mdast, so the linter lists it as unchecked. An unchecked component is not a fault and does not change the result of the page. Each rule starts as a warning (D13), and it becomes an error when all pages pass it.

The linter reads whole pages, so it does not wait for the split. It runs on the docs pages as they are now. After the split, it reads the composed page. Each step then becomes its own prose snippet, and the page puts the step tags inside `<Steps>`. The page rule allows one wrapper element that the archetype of the page names, with only snippet tags inside it. Each site gives `Steps` to MDX in `mdx-components`, so a page needs no import that is not a snippet.

The tutorial archetype requires a "Complete code" section that cites an example file by symbol. The SDK examples compile in CI, so the tutorial then shows code that compiles. The citation needs the extractor (D5), a `<Snippet>` renderer on the docs site, and one example file for each tutorial. No SDK example matches the mixnet or the stream tutorial today. Until those exist, the linter checks only that the section exists.

Implementation details. Where a detail is not here, the implementer picks the simplest choice and states it in the PR.

| Topic | Decision |
|---|---|
| `diataxis` values | `tutorial`, `how-to`, `reference`, `explanation` (the Diataxis part of P10). `how-to` maps to `runbook.json`, and `tutorial` to `tutorial.json`. Another value gives one warning and no archetype check. A page with no field gets no check. |
| Frontmatter | Read with `parseFrontmatter` in `lib/retrieval/mdx.mjs` (gray-matter). 53 of the 65 operator pages have no frontmatter today, so task 9.10 adds a block that holds `diataxis` alone. `seo.ts` reads other fields, so the site output does not change. |
| Archetype file shape | `{ "sections": [{ "name", "required", "depth"?, "heading"?, "element"? }], "languages": [...], "languageFixes": { "shell": "sh" }, "metaKeys": [...], "rules": { "<rule id>": "warn" } }`. The level of each rule is in `rules`, and `lint.mts` applies it. A required section with `element` is that JSX element (`Steps`). A required section with `depth` is a heading at that depth, with the text `heading` when one is given; the text is compared with no explicit anchor. |
| `placeholders.json` shape | An array of `{ "name"?, "flag"?, "description", "example"?, "aliases"?: [] }`, sorted by `name`, then `flag`. Each entry has a `name` or a `flag`, or both. The linter uses the entries with a `name`. A token in two entries fails the test of the list. |
| Token grammar | A token is `<` + `[A-Z][A-Za-z0-9_./-]*` + `>`: a placeholder starts with a capital letter (decided 2026-10-16), so a hostname such as `<api.nyx.yourdomain.tld>` or a word such as `<file>` is not one. The rule skips a closing tag, a tag with attributes, a self-closing tag, `<<` (heredoc), and the HTML element names. It skips `rust`, `ts`, `html`, and `xml` blocks. The other false positives stay warnings. |
| `Steps` | An `mdxJsxFlowElement` with the exact name `Steps`, at any depth. `TestingSteps` and `QuicDeploymentSteps` do not match. Each heading inside `Steps` is a step, because the counter numbers depths 2 to 6. |
| Explicit anchor | The Nextra 4.6.1 rule (`remark-custom-heading-id.js`): the regex `\s*\[#([^]+?)]\s*$` on the last child of the heading, when that child is `text`. Before the split, the anchor does not have to equal the slug. |
| Steps per procedure | A procedure is one `Steps` element. On a page with two or more, each `Steps` has a heading at depth 2 to 4, or the start of a tab panel, before it, with no other `Steps` between the two and the element. |
| Required sections | Runbook: a depth 1 heading, one or more `Steps`, and one or more headings inside each `Steps`. Tutorial: one or more `Steps`, and a depth 2 heading "Complete code". Heading text matches with no change of case. No rule checks the order of sections in the first version. |
| Fence meta | `filename`, `copy`, `showLineNumbers`, `{...}` line ranges, and `/.../` word highlights. No page uses a meta string today. |
| TSX component | A JSX element whose name comes from an import with a path that does not end in `.mdx` or `.md`. Elements from `nextra/components` (`Callout`, `Tabs`, `Steps`) are not TSX components, because their children stay in the mdast. A missing import file gives a warning and no crash. |
| Fixtures | `lib/archetypes/fixtures/`, with a small placeholder list of their own. The inliner takes `root`, so a bare import path resolves against the fixture root as it does against the docs root (`tsconfig` `baseUrl`). |

The design rejects rules for procedures in prose, applied in review. No such rule exists for the form of a guide today, and a rule in prose cannot fail a build.

### D18: The docs site renders the snippets of this repository, and its pages are split in two steps

The docs site (`documentation/docs/`) is in this change. It is the site that builds the pages of this repository from imports (P11). Its pages are split in two steps:

| Step | Pages | Condition to start |
|---|---|---|
| 1 | `content/network/` (52) and the hand-written pages of `content/developers/` (83 of 143; the 59 TypeDoc pages under `api/` and the 1 page in `archive/` stay whole) | The pilot of stage 1 passes, and the alias and the generators below work on the docs site |
| Review | | The team reads the result of step 1 and decides on step 2 (see the measures) |
| 2 | `content/operators/` (68), `content/apis/` (5), and the 2 root pages | The review passes, and each operator page passes the runbook lint (stage 8) |

The snippet files go in `.nym-codex/snippets/`, with the other snippets of this repository. The id of a docs snippet is its path, as for each prose snippet. The directory of a docs snippet follows the route of its page (`nym/developers/rust/...`). A duplicate id fails the record builder, so a collision of two snippet paths shows at once. The pages stay in `documentation/docs/content/`, because Nextra routes the docs site from there. `.nym-codex/manifest.json` lists a page root for each site of this repository:

```json
"sites": {
  "docs": { "pages": "documentation/docs/content" }
}
```

The record builder, the page check, the in-use rule, and the link map read each page root. A link map is per site. The push job pushes all snippets and records, and the link map of the docs site, so a reader of codex can link a snippet to its page on the docs site.

The docs site sets the `@snippets/nym/*` alias to `.nym-codex/snippets/*` as a `tsconfig.json` `paths` entry, which both bundlers apply. A `turbopack.resolveAlias` key `@snippets/nym` did not reach the subpaths (build 2, 1,110 errors). The Turbopack `build` is the one that must pass, because CI and the Vercel deploy run it; `build:webpack` is a fallback and optional. The directory is inside the docs package, at `documentation/docs/.nym-codex/`. A first build with the directory at the repository root failed: Next.js 15.5 needs `turbopack.root` to equal `outputFileTracingRoot`, it kept the docs package as the root, and Turbopack reads no file outside its root, so each `@snippets` import failed to resolve (1,110 errors). `outputFileTracingRoot` stays at the docs package, because the MCP tracing paths and the Vercel function bundle resolve against it. The extractor and the adapters still read Rust source and OpenSpec specs from the repository root: they are Node scripts and not part of the bundle. Only a docs page that imports a monorepo package directly would need both roots at the repository root, and that limit applies to the docs site with or without snippets.

A snippet imports no file (D4). Today a docs page imports its components: `nextra/components` in 62 pages, `components/client-demos` in 14, the threat-model views, and the version components. After the split, each component that a snippet uses comes from the `mdx-components` of the site. The record builder writes the names of the JSX elements in a body to `meta.components`. The page check of a site fails when a page imports a snippet that uses a component the site does not give. So a snippet with a docs demo works on the docs site, and fails on another site only if a page of that site imports it. The comment in the docs `mdx-components.jsx` says that each page imports its own components. That rule changes.

An `export` that needs an import cannot move into a snippet. 16 pages of step 1 export scenario data (`export const scenario = requireGenericScenario(...)`): the configuration pages, the worked examples, the two-layer model, the two mode pages, and two developer pages. Those pages wait for the model citations of stage 4 on the docs site (task 6b.5), and are split after it.

`split` makes a page wait, and names the reason, in six more cases. The page stays a whole file, and the next run tries it again.

| Case | Pages of step 1 (2026-10-16) | What ends the wait |
|---|---|---|
| A `.md` page: a page that imports snippets is `.mdx` | 27 | A rename to `.mdx`, with the compile check |
| A component that `mdx-components` does not give | 19 | Decided 2026-10-16: these pages stay whole. They are demo pages whose value is the demo, not reuse. A page-local component (an MDX module takes `components` as a prop) stays the way out if one of them needs reuse |
| A `mermaid` block | 6 | A diagram renderer on the docs site (task 10.6) |
| A value used as `{X}` (`RUST_MSRV`, `stats`) | 4 | A way to give a snippet the value; MDX gives a snippet no scope of the page |
| A heading that is not a cut: inside a JSX element, or at depth 5 or 6 | 3 | The runbook form of stage 8 (step headings at depth 3 or 4, `diataxis: how-to`) |
| Text next to a `<Steps>` tag and outside a step | 0 | |

The components that `mdx-components` gives are a short list in `sites.docs.components` of the manifest, and a test keeps `mdx-components.jsx` in agreement with it. Only light components join the list, because the file is part of every page. A dry run of step 1 on 2026-10-16 split 64 of the 135 pages into 370 snippets, and the text outputs were identical before and after.

The page check applies only to a page that imports a snippet. A docs page that is not split yet is a whole page, not a fault.

`split` keeps each JSX element whole in one snippet, and does not cut at a heading inside one (`Tabs`, `Callout`, `AccordionTemplate`). `Steps` is the exception: each heading inside it starts its own snippet, and the page holds the `<Steps>` wrapper (D17). The per-snippet compile of D10 finds a cut through an element that this rule misses.

The review after step 1 has three measures: the share of pages that pass the round trip with no hand edit, the count of JSX cases that need a new `split` rule, and the files and commands that a docs writer needs for one paragraph edit. If the review fails, the docs pages stay whole files, and a tool derives their records from headings (D13). The record format is the same, so no consumer changes.

#### Text outputs of the docs site

Three build scripts read the docs pages as text. A fourth, `generate-typedoc-meta.mjs`, reads only the file names of the TypeDoc output, and the split does not change it. The TypeDoc pages stay whole files (D1).

| Script | Output | How it reads a page today | After the split, with no change |
|---|---|---|---|
| `generate-llms-txt.mjs` | `public/llms-full.txt` | `collectPages`, which calls `inlineMdxPartials` and then `stripMdx` | `inlineMdxPartials` resolves a bare path against the docs root. It does not find an `@snippets/` path, and it skips an import that it does not find, with no error. So the page loses all its text, and the build passes. |
| `generate-index.mjs` | `public/docs-index.json`, which the MCP server reads | The same, then `chunkPages` | The same loss. Also, `splitByHeadings` reads an explicit anchor only in the `{#id}` form. Nextra 4 uses `[#id]`, so the heading text becomes `Foo [#foo]`, and the chunk id and URL become `#foo-foo`. |
| `generate-page-markdown.mjs` | `public/<page>.md`, which "copy as markdown" and `llms.txt` point at | Its own file walk, then `stripMdx`. It does not call `inlineMdxPartials` | The page loses all its text. This gap exists today for partials: an operator page that imports a partial has no partial text in its `.md` file. |

The plan for the three scripts:

1. **One compose function.** `inlineMdxPartials` in `lib/retrieval/mdx.mjs` stays the one function that turns a page file into the text of the page. It also resolves `@snippets/<repo>/` (to `.nym-codex/snippets/` for this repository), and it puts the text of each `<Snippet>` citation in place of its tag: a diagram as a `mermaid` fence, a code item as a fenced block with its `lang`, and a model entity as its text projection. It writes each `snippet:` link as the route and anchor of its target, from the link map of the site. The record builder, this function, and the `<Snippet>` server component (D9) resolve a citation with the same resolver, so the three cannot disagree. The round trip of D10 and the print command of task 5.1 call the same function.
2. **Strict.** An import or a citation that does not resolve throws, with the page file and the line. The silent skip goes. The function reads no import line inside a code fence (no page has one today, but a code example could). Nextra already fails the site build on such an import, so a strict check rejects no page that builds today.
3. **The mirror composes too.** `generate-page-markdown.mjs` calls `inlineMdxPartials` before `stripMdx`. This change lands before the first split, on its own, so that its diff (the partial text that the mirror gets) is not mixed with the diff of a split.
4. **Explicit anchors.** `splitByHeadings` reads `[#id]` as well as `{#id}`. The chunk id and URL then use the anchor of the snippet, and a heading edit does not change them. `llms-full.txt` and the mirror remove `[#id]` from each heading, because a reader of the text has no use for it.
5. **The link map is one function.** `pageLinks(site)` reads the import lines of the page root of a site and returns snippet id to page path and anchor. The generators, the `a` override of D9, and the push job call it.
6. **Acceptance for each batch.** Run the three scripts before the split of a batch and after it, with no embedding key. `llms-full.txt` and the `.md` mirror must be identical, apart from the `@generated` date. In `docs-index.json`, the `id`, `url`, `heading`, and `text` of each chunk must be identical. This is a round trip for the whole site, and it is stricter than the `git diff` of D10, because it also checks link resolution and the composition of nested imports.

Until stage 6, the docs index reads composed pages. Stage 6 moves it to records (task 6.1), and `llms-full.txt` and the mirror keep the compose function.


### Placeholders

These are the ones that change this design when an owner fills them.

| Placeholder | Where it lands |
|---|---|
| TBD(task 2.3): the qualifier rules for a code id | D3 and D5. The code id form and the body file names are provisional until then. |
| TBD(Max): the relation `creates` | D4c, the `RefRel` list. |
| Decided 2026-10-16: the authority field (P9) | D2 and the record requirement of the spec: `authority` is `normative`, `descriptive`, or `illustrative`, set by kind. |
| TBD(threat-model owner): the exception list of the integrity check | D4b. The list has one known entry. |
| TBD(infra): the kind of write credential for codex | D8. |
| Decided 2026-10-16: codex follows `develop` (P18) | D8. |
| TBD(stage 6 owner): the gain in recall that keeps a mechanism on | D4e. |
| TBD(stage 0 owner): the baseline numbers | D4e and D13. |
| TBD(Max): the facet vocabulary (P10), apart from the Diataxis type, which D17 decides | D16. Candidates come from the hand-made audit blocks. |
| TBD(Max): the first-section `title` check against a second site (P26) | D4. The check blocks reuse of a first-section snippet on a page with a different title. |
| TBD(Max): the site that renders the first viewpoint, and who runs the generator (P27). The viewpoint is the per-spec face | D16. |
| TBD(Max): the owner of the placeholder list (P28). Task 9.4 chooses the name for each value with more than one. The rest of P28 is decided | D17. |

## Risks

| Risk | Mitigation |
|---|---|
| A push credential for codex in this repository's CI | Scope it to the codex repository alone, and bind it to one producer repository. codex CI rejects a push that touches a path outside the pusher's directory, or that names another repository. |
| A record of a repository that is not public enters codex while codex is private, and becomes public with its history | The push job checks the public list before it pushes, and the codex checks reject a branch from a repository that is not public, from the first push. A rejected branch is deleted, and the job opens no pull request. A person audits each ref and the full history before codex becomes public (D11). |
| About 2,600 authored files in a hidden directory are hard to find | The tools take the directory from one constant (`CODEX_DIR` in `lib/snippets/repo.mts`). A move to a visible directory is one rename. |
| Split sections are hard to read alone, and a second site shows that | Stage 3 rewrites them, with a measured share. The docs pages render as before in the meantime. |
| Stage 5 needs people who know why each requirement exists, and it has no owner | Name an owner before stage 5 starts. The coverage report shows the gap until then. |
| A reviewer sees fragments | The page file shows the order and the ids. A local command prints a page with the text of each snippet in place of its import, and the docs preview of each PR shows the page. |
| tree-sitter grammars add a dependency and WASM files | The shared index needs the same ones. Add them once. |
| Content that is not in codex today enters this repository | The split takes the pages that codex holds and takes content from no other source. If codex is not public at that time, this repository shows the pages first. |
| An archetype that is too strict makes authors work around it | Most sections are optional. A rule joins only with a count from the present pages. If more than one how-to page in five needs an exception after the archetype stage, the archetype changes before the split of the guides. |
| A change to the threat model alters a claim that many pages use | CODEOWNERS on the model directory, the integrity check, and the PR comment, which lists each entity whose record changes. |

## Verification

- Parser unit tests on fixture files: whole item, method, trait method, missing symbol, ambiguous symbol, doc comment and attribute grouping.
- The round trip and the per-snippet compile of D10 on the pilot section, then on all Nym network pages.
- For each replaced Rust fence, a comparison of the extracted body with the fence. List each difference in the PR as a stale hand copy or an extractor fault.
- The record build is stable: two runs on one commit give identical bytes.
- The codex checks pass on the pushed paths, and a record with a wrong id prefix, an edge to an id that no repository provides, a path outside the pusher's directory, a repository that is not public, or a view with an input that is not public fails them.
- Lint fixture tests: one passing page and one failing page for each archetype rule, and a procedure in a nested `.mdx` import.
- For the index (tasks section 6): recall at 6 on the labelled developer set is not lower than the baseline of task 0.2.

The agent sandbox has no network and no git, so the user runs `pnpm install`, the tests, the builds, and each push.

### D19: The tools are TypeScript

Decided by the user, 2026-10-17. The build and check tools of this change are TypeScript modules (`.mts`), not plain JavaScript (`.mjs`). The Nym stack is Rust and TypeScript, and a plain JavaScript tool has no type check: `tsc` read some `.mjs` files (through `allowJs`) but checked none, so nothing checked that the records match the record types in `lib/retrieval/types.ts`.

| Choice | Reason |
|---|---|
| `.mts`, not `.ts` | The docs `package.json` has no `"type": "module"`. `.mts` is an ES module for Node and for `tsc` with no change to the package type of the Next app. |
| Node runs the file (type stripping) | No build step and no new dependency. It needs Node 22.18+ or 23.6+; CI and the Vercel project use Node 24. |
| Syntax that Node can remove only | `erasableSyntaxOnly`: no `enum`, `namespace`, or parameter properties. |
| `tsconfig.tools.json`, strict | `strict`, `noUncheckedIndexedAccess`, `noImplicitReturns`. CI runs it (`pnpm typecheck:tools`). The Next app keeps its own `tsconfig.json`. |
| The mdast types through remark | `ReturnType` of the remark parser gives the mdast and MDX node types, so the tools need no direct type dependency. |

Order: `lib/archetypes/` first, then `lib/snippets/`, then their tests as `.test.mts` in the same check (all done, 2026-10-17). `lib/retrieval/` and `scripts/next-scripts/` stay JavaScript, because the shared index (`add-shared-retrieval-index`) replaces them. The shared index is written in TypeScript too.

The Next app imports no tool. Next's webpack setup gives SWC only `.ts` and `.tsx` files as TypeScript, so a tool module in the site bundle fails the webpack build. The site reads what the tools write into `.nym-codex/build/`: `model.jsonl` (`threat-model.mts`) and `links-docs.json` (`links.mts`, the route of each snippet). This is the form codex has already, where `push.mts` writes the link map as `pages.json`.

### D20: codex is an archive, not a site

codex holds data that producers push to and readers read from. It has no site build and no deployment. A site is one rendering of the records, and each site builds from its own repository or from a codex checkout (D21). The layout:

```
snippets/<repo>/
  manifest.json                                  repo, github, the source commit, the enforced list
  prose.jsonl code.jsonl diagram.jsonl model.jsonl   the records; the edges are in refs
  pages.json                                     snippet id to page path and anchor on the producer's site
  **/<name>.mdx | <name>.mmd                     the snippet files, for a site that imports them
openspec/<repo>/specs/<spec>/spec.md             the producer's OpenSpec specifications, as they are
records/<repo>/openspec.jsonl                    one record for each requirement block, checked against openspec/<repo>/specs/
viewpoints/<viewpoint>.json                      stakeholder, concerns, selections, template (D16)
views/<viewpoint>/**/<page>.md                   generated views (D16)
.github/snippet-owners.json                      each owned path, its owner, and visibility: public
```

`snippet-owners.json` gives `snippets/<repo>/`, `openspec/<repo>/` and `records/<repo>/` to each public producer, and `viewpoints/` and `views/` to the owner of the view generator (P27). It is the one list of public repositories (D11). A path with no entry belongs to codex: no push can change it, and people change it with a pull request.

codex holds no pages. A split page is part of the site that shows it: the pages of this repository are the docs site pages (D18). The docs site shows as little of the specification content as it can: when the Nym network specification pages are split (task 3.1), their snippets become records in `.nym-codex/`, and a docs page imports one only when the docs need it. Content that a producer holds reaches codex only through that producer's push, and codex holds no second copy of it. `nym-vpn-client` is a producer: it holds and pushes its own OpenSpec specifications and specification pages (task 13.12). Content that no repository holds stays in codex as codex-owned data, for example the papers. The NymVPN OpenSpec specifications (`openspec/nym-vpn-client/`), the specification pages that no producer has split yet, the NymVPN threat model and the system map stay codex-owned until a producer takes them (tasks 3.1, 3.4, 3.5 and 13.12).

The two kinds of specification take different forms. An OpenSpec specification is normative, and each requirement is already a named unit, so the specification stays one file and an adapter derives one record for each requirement (task 7.1). A specification page is descriptive prose, so it becomes snippets, with citations in place of its code fences. The rule is the same for each producer.

The requirement records come from one extractor, the `openspec` module of the retrieval-indexer package. The producer's push runs it and writes `records/<repo>/openspec.jsonl` in the same commit as `openspec/<repo>/specs/`, with the producer's authored edges as `refs`. codex runs the same extractor on the pushed specifications, with `enforced` from `snippets/<repo>/manifest.json`, and fails when any field but `refs` differs. So a push commit is complete on its own, and codex needs no write credential of its own. A producer with only OpenSpec specifications runs the package's `retrieval-openspec push` command.

Checks replace the site build. On each push branch and on the default branch, codex CI checks that:

| Check | Fails on |
|---|---|
| Owned paths | A push that changes a path that `snippet-owners.json` does not give to the pusher |
| Public repository | A push from a repository that is not on `snippet-owners.json` as public, or a branch, path, or manifest that names a repository other than the credential's (D11) |
| View inputs | A view or a generated record with an input id that no public `snippets/*/` or `records/*/` provides (D16) |
| Records | A line that is not a record of its file's kind, or an id that does not start with `<repo>/` |
| Edges | An edge to an id that no `snippets/*/` or `records/*/` provides (task 6c.3) |
| Link map | A `pages.json` entry for an id with no record |
| Manifest | A manifest with no source commit |
| Specifications | An `openspec/<repo>/specs/<spec>/spec.md` with no `## Requirements` section or no `### Requirement:` block |
| Derived records | A `records/<repo>/openspec.jsonl` that is missing, out of order, or differs in any field but `refs` from a fresh run of the extractor on `openspec/<repo>/specs/`, or a `records/<repo>/` with no specifications |
| Claim count (warning) | A requirement block with 4 or more sentences that hold an RFC 2119 keyword before its first scenario (D15). It reports and does not fail |

The checks are a small toolchain with no app. The design rejects a codex site next to the archive. Such a site is a second rendering of content that the docs site already shows, and a site build is a weak check of data: it fails on a missing import, but it passes a record with a wrong id prefix or an edge to nothing.

### D21: Readers read a pinned commit, and the MCP server reads the store

A software reader reads a checkout of the archive at a pinned commit. The software readers are the retrieval indexer, the coherence agent, and rendering sites (for example auditor docs built from the assurance viewpoint). People also read codex on GitHub, with no pin. A pin makes the build of a reader repeatable, and a push to codex cannot change a page that a reader has already deployed. The reader moves its pin, and its build then finds a renamed or deleted id. A rendering site selects records through a viewpoint. codex holds no list of its readers and no fact about any reader.

A producer writes to the archive and does not read from it. The docs site of this repository builds from `.nym-codex/` in this repository.

The MCP server does not read the archive. It reads the public store. The retrieval indexer is the one writer of the store (`add-shared-retrieval-index` decision 3). It reads records from a producer checkout or a codex checkout, each at a pinned commit. Each public producer runs it in its own CI and upserts its shard to the public store. The indexer reads visibility from `snippet-owners.json` (D11). It writes nothing for a repository that is not on the public list, and reports it.

How the parts connect:

```
PRODUCERS (each writes only its own part)

public repositories (nym, nym-vpn-client)
┌──────────────────────────────┐
│ CI: retrieval indexer        │
│ CI: snippets push job        │
│   reads snippet-owners.json  │
│   and stops before the push  │
│   if its repository is not   │
│   public                     │
└──┬─────────────────┬─────────┘
   │ public shards   │ records, edges,
   │                 │ manifests
   │                 ▼
   │   ┌────────────────────────────┐
   │   │ codex (public archive)     │
   │   │ snippets/<repo>/           │
   │   │ viewpoints/, views/        │
   │   │ .github/snippet-owners.json│ (visibility, one file)
   │   └─────────────┬──────────────┘
   │                 │ read at a pinned commit
   ▼                 │
public store         │
   │                 │
   ▼                 │
public MCP           │
                     ▼
READERS OF THE ARCHIVE (pinned commit, records chosen through a viewpoint)
  rendering sites (for example auditor docs), the coherence agent, people on GitHub
```

## Follow-ups (not this change)

- The 210 `file.rs:NN` citations of `nym-vpn-client` as code citations. Its specifications and its push are in this change (tasks 3.4 and 13.12).
- `add-shared-retrieval-index` Q4 option 2 has the MCP server read the edges from `prose.jsonl`. D21 forbids an MCP read of the archive, so that change resolves Q4 with the edges in each store (option 1) or changes D21.
- Viewpoints after the first one.
- The missing L2 assessment in the `end-to-end` scenario, and the 16 verdicts that the per-actor assessments do not state.
- The 10 NymVPN threat diagrams, codex-owned data in `threat-model/diagrams/nymvpn-diagrams.ts` and drawn as Mermaid in the codex threat-model pages until `nym-vpn-client` holds and pushes them. Each states its claim in a code comment today, so the claim needs a data field before a tool can project it.
