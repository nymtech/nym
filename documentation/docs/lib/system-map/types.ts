import type { ReactNode } from "react";

// Rows of the system-map grid, top to bottom. Each has a group file under
// .nym-codex/snippets/network/infrastructure/system-map/groups/<operator>.mdx.
export const OPERATORS = [
  "nym-api",
  "nyx-blockchain",
  "centralised-infra",
  "decentralised-infra",
] as const;
export type Operator = (typeof OPERATORS)[number];

// Columns of the grid, left to right.
export const AREAS = [
  "discovery",
  "directory",
  "network-access-credentials",
  "network-infrastructure",
] as const;
export type Area = (typeof AREAS)[number];

export const OPERATOR_LABELS: Record<Operator, string> = {
  "nym-api": "Nym API",
  "nyx-blockchain": "Nyx blockchain",
  "centralised-infra": "Centralised infrastructure",
  "decentralised-infra": "Decentralised infrastructure",
};

export const AREA_LABELS: Record<Area, string> = {
  discovery: "Discovery",
  directory: "Directory",
  "network-access-credentials": "Network access credentials",
  "network-infrastructure": "Network infrastructure",
};

// One card. Consumers have no operator and sit in the rail. `text` is the body as
// plain text, for the filter.
export interface Block {
  id: string;
  title: string;
  operator: Operator | null;
  area: Area | "consumers";
  text: string;
  body: ReactNode;
}
