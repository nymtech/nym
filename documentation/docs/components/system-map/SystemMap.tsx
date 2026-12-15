import { MDXRemote } from "nextra/mdx-remote";
import { loadBlocks, loadGroups } from "lib/system-map/load";
import type { ReactNode } from "react";
import type { Operator } from "lib/system-map/types";
import SystemMapClient from "./SystemMapClient";

// Renders the MDX bodies here on the server and passes them to the client view as
// React nodes. MDXRemote in a client component would pull mdx-components, and its
// node:fs imports, into the browser bundle.
export default async function SystemMap() {
  const [blocks, groups] = await Promise.all([loadBlocks(), loadGroups()]);
  return (
    <SystemMapClient
      blocks={blocks.map(({ compiledSource, ...b }) => ({ ...b, body: <MDXRemote compiledSource={compiledSource} /> }))}
      groups={
        Object.fromEntries(
          Object.entries(groups).map(([op, src]) => [op, <MDXRemote key={op} compiledSource={src} />]),
        ) as Record<Operator, ReactNode>
      }
    />
  );
}
