import fs from "node:fs";
import path from "node:path";
import matter from "gray-matter";
import { compileMdx } from "nextra/compile";
import { AREAS, OPERATORS, type Area, type Block, type Operator } from "./types";

// Reads data/system-map/ at build time. Server only. A malformed file throws, so
// a typo fails the build and cannot drop a block from the map. These bodies sit
// outside .nym-codex/snippets, so the snippet prose and link checks do not cover them.

const ROOT = path.join(process.cwd(), "data", "system-map");

export type Compiled<T> = Omit<T, "body"> & { compiledSource: string };

function fail(file: string, message: string): never {
  throw new Error(`${path.relative(process.cwd(), file)}: ${message}`);
}

function oneOf<T extends string>(file: string, field: string, value: unknown, allowed: readonly T[]): T {
  if (!allowed.includes(value as T)) fail(file, `${field} must be one of ${allowed.join(", ")}, not ${String(value)}`);
  return value as T;
}

function walk(dir: string): string[] {
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .flatMap((e) => (e.isDirectory() ? walk(path.join(dir, e.name)) : e.name.endsWith(".mdx") ? [path.join(dir, e.name)] : []))
    .sort();
}

async function read(file: string) {
  const { data, content } = matter(fs.readFileSync(file, "utf8"));
  return { data, compiledSource: await compileMdx(content, { filePath: file }) };
}

export async function loadBlocks(): Promise<Compiled<Block>[]> {
  const dir = path.join(ROOT, "blocks");
  const blocks = await Promise.all(
    walk(dir).map(async (file) => {
      const { data, compiledSource } = await read(file);
      if (typeof data.title !== "string" || !data.title) fail(file, "title is missing");
      const area = oneOf(file, "area", data.area, [...AREAS, "consumers"] as const);
      const consumer = area === "consumers";
      const operator = consumer ? null : oneOf(file, "operator", data.operator, OPERATORS);
      const connects = consumer ? ((data.connects ?? []) as unknown[]).map((op) => oneOf(file, "connects", op, OPERATORS)) : [];
      return {
        block: {
          id: path.relative(dir, file).replace(/\.mdx$/, "").split(path.sep).join("/"),
          title: data.title as string,
          description: data.description as string | undefined,
          operator,
          area,
          connects,
          compiledSource,
        },
        order: typeof data.order === "number" ? data.order : 1,
      };
    }),
  );
  const rank = (area: Area | "consumers") => (area === "consumers" ? AREAS.length : AREAS.indexOf(area));
  return blocks
    .sort(
      (a, b) =>
        rank(a.block.area) - rank(b.block.area) ||
        OPERATORS.indexOf(a.block.operator ?? OPERATORS[0]) - OPERATORS.indexOf(b.block.operator ?? OPERATORS[0]) ||
        a.order - b.order ||
        a.block.title.localeCompare(b.block.title),
    )
    .map((b) => b.block);
}

// One group file per row, named after the operator key.
export async function loadGroups(): Promise<Record<Operator, string>> {
  const dir = path.join(ROOT, "groups");
  const entries = await Promise.all(
    OPERATORS.map(async (op) => {
      const file = path.join(dir, `${op}.mdx`);
      if (!fs.existsSync(file)) fail(file, "the group file for this row is missing");
      return [op, (await read(file)).compiledSource] as const;
    }),
  );
  return Object.fromEntries(entries) as Record<Operator, string>;
}
